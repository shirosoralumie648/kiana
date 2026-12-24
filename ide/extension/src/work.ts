// Work owns its conversation and PM directory. The IDE intentionally
// uses the same personal routing, account proof and ledger as the terminal.
import { execFile } from 'node:child_process';
import { executable } from './host';
import type { Host, Location, Message } from './host';
import { activityTickets } from './work_projection';
import type { WorkProjectionInput } from './work_projection';

type Card = {
  requestId: string;
  tool: string;
  reason: string;
  summary: string;
  allowOnce: boolean;
  expiresAt: number;
};
type Choice = { name: string; device: string; project: string };
type Ticket = WorkProjectionInput & {
  taskId: string;
  state: string;
  objective: string;
  project?: string;
  device?: string;
  access?: string;
  attention?: string;
  choices?: Choice[];
  plan?: { reason: string; routingNote: string; suggestedDevice?: string };
  approvals?: Card[];
  acceptanceCriteria?: string[];
  network?: boolean;
};
type Desk = { conversation: Message[]; tickets: Ticket[] };
type Portfolio = { tickets: (Ticket & { id: string })[] };
export type Decision = { label: string; detail: string; args: string[] };
type Update = () => void;

export class Work {
  private readonly abort = new AbortController();
  private fetching = false;
  private version = 0;
  private location: Location | undefined;
  private timer: NodeJS.Timeout | undefined;
  messages: Message[] = [];
  tickets: Ticket[] = [];
  busy = false;
  warning = '';
  constructor(
    private host: Host,
    private update: Update,
  ) {}
  get destination() {
    return this.location;
  }
  get loading() {
    return this.fetching;
  }
  get active() {
    return this.tickets.filter(
      (t) =>
        t.attention ||
        t.approvals?.length ||
        !['accepted', 'cancelled', 'canceled', 'expired', 'rejected', 'failed', 'closed'].includes(t.state),
    );
  }
  get activity() {
    return activityTickets(this.tickets, this.active);
  }
  private run(args: string[]): Promise<string> {
    if (this.abort.signal.aborted || this.host.location !== this.location) throw Error('changed');
    return new Promise((resolve, reject) => {
      const child = execFile(
        executable(this.host.bin, 'kiana'),
        ['work', ...args],
        {
          cwd: this.host.root,
          windowsHide: true,
          timeout: args[0] === '-p' ? 600000 : 30000,
          maxBuffer: 4 * 1024 * 1024,
          signal: this.abort.signal,
          encoding: 'utf8',
          env: { ...process.env, NO_COLOR: '1' },
        },
        (err, stdout) => (err ? reject(Error('Work command failed')) : resolve(stdout.trim())),
      );
      // Print mode consumes stdin before starting even when text is in argv.
      child.stdin?.end();
    });
  }
  private accept(desk: Desk) {
    this.messages = desk.conversation
      .slice(-100)
      .map((m) => ({ role: m.role === 'user' ? 'user' : 'assistant', text: m.text }));
    this.tickets = desk.tickets;
    this.warning = '';
  }
  private async personal() {
    const account = JSON.parse(await this.run(['home', '--json']));
    if (!account.ready) return null;
    const portfolio: Portfolio = JSON.parse(await this.run(['portfolio', '--json']));
    return portfolio.tickets.map((t) => ({ ...t, taskId: t.id }));
  }
  async refresh() {
    if (this.fetching || this.busy || this.abort.signal.aborted) return;
    const version = this.version;
    this.fetching = true;
    try {
      const next = this.host.location;
      if (this.location !== next) {
        this.location = next;
        this.messages = [];
        this.tickets = [];
      }
      if (next === 'local') {
        const list = await this.personal();
        if (version === this.version) {
          this.tickets = list ?? [];
          this.warning = list === null ? '尚未建立个人工作台，请先在 Work 终端完成设置。' : '';
        }
      } else {
        const result = JSON.parse(await this.run(['pm', 'status', '--json']));
        if (version === this.version) this.accept(result);
      }
    } catch {
      if (version === this.version) {
        this.tickets = [];
        this.messages = [];
        this.warning = '无法连接管家。请检查账号和 pm.location。';
      }
    } finally {
      this.fetching = false;
      this.update();
    }
  }
  show(active: boolean) {
    if (this.timer) clearInterval(this.timer);
    if (!active || this.abort.signal.aborted) return;
    void this.refresh();
    this.timer = setInterval(() => void this.refresh(), this.location === 'local' ? 10000 : 1400);
  }
  /** True once the message is in the conversation, even if no reply comes. */
  async send(text: string) {
    if (this.busy) return false;
    if (!this.location) await this.refresh();
    if (!this.location) return false;
    this.busy = true;
    this.warning = '';
    this.version++;
    this.messages.push({ role: 'user', text });
    this.update();
    try {
      if (this.location === 'local') {
        const answer = await this.run(['-p', '--', text]);
        this.messages.push({ role: 'assistant', text: answer || '已交给管家。' });
        this.messages = this.messages.slice(-100);
        const tickets = await this.personal();
        this.tickets = tickets ?? [];
        if (tickets === null) this.warning = '尚未建立个人工作台，请先在 Work 终端完成设置。';
      } else {
        this.accept(JSON.parse(await this.run(['pm', 'send', '--json', '--', text])));
      }
    } catch {
      this.warning = '未收到管家的回复。请先核对进行中的任务，再考虑重新发送。';
    } finally {
      this.busy = false;
      this.update();
    }
    return true;
  }
  decisions(ticket: Ticket): Decision[] {
    if (this.location === 'local') return [];
    const id = ticket.taskId;
    const contract = [
      ticket.objective,
      ticket.plan?.reason,
      ticket.plan?.routingNote,
      ticket.plan?.suggestedDevice,
      ticket.project,
      ticket.device,
      ticket.access + (ticket.network ? ' + network' : ''),
      ...(ticket.acceptanceCriteria ?? []),
    ]
      .filter(Boolean)
      .join('\n');
    const options: Decision[] = [];
    for (const choice of ticket.choices ?? []) {
      options.push({
        label: '派给 ' + choice.name + ' · ' + choice.project,
        detail: contract + '\n' + choice.device + ' · ' + choice.project,
        args: ['choose', id, choice.device, choice.project, '--confirm'],
      });
    }
    for (const a of ticket.approvals ?? []) {
      const detail = [
        contract,
        a.tool,
        a.reason,
        a.summary,
        a.requestId,
        new Date(a.expiresAt).toLocaleString(),
      ].join('\n');
      if (a.allowOnce && a.expiresAt > Date.now())
        options.push({
          label: '允许一次 · ' + a.tool,
          detail,
          args: ['approve', id, a.requestId, '--confirm'],
        });
      options.push({ label: '拒绝 · ' + a.tool, detail, args: ['deny', id, a.requestId] });
    }
    if (['queued', 'running'].includes(ticket.state))
      options.push({
        label: '取消派工',
        detail: contract,
        args: ['cancel', id],
      });
    return options;
  }
  async decide(choice: Decision) {
    if (this.busy || this.location === 'local') return;
    const current = this.tickets
      .flatMap((t) => this.decisions(t))
      .find((d) => d.detail === choice.detail && JSON.stringify(d.args) === JSON.stringify(choice.args));
    if (!current) throw Error('stale');
    this.busy = true;
    this.version++;
    this.update();
    try {
      this.accept(JSON.parse(await this.run(['pm', ...current.args, '--json'])));
    } finally {
      this.busy = false;
      this.update();
    }
  }
  dispose() {
    this.abort.abort();
    if (this.timer) clearInterval(this.timer);
  }
}
