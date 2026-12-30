// Work owns its conversation and PM directory. The IDE intentionally
// uses the same personal routing, account proof and ledger as the terminal.
import { execFile } from 'node:child_process';
import * as vscode from 'vscode';
import { executable } from './host';
import type { Host, Location, Message } from './host';
import { activityTickets } from './work_projection';
import type { WorkProjectionInput } from './work_projection';

type Card = {
  requestId: string;
  instanceId?: string;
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
  pendingApprovals?: { requestId: string; instanceId?: string | null }[];
  acceptanceCriteria?: string[];
  network?: boolean;
};
function awaitingReceipt(ticket: Ticket, card: Card) {
  return (
    !!card.instanceId &&
    ticket.pendingApprovals?.some((p) => p.requestId === card.requestId && p.instanceId === card.instanceId)
  );
}

type Desk = { conversation: Message[]; tickets: Ticket[] };
type Portfolio = { tickets: (Ticket & { id: string })[] };
export type Decision = { label: string; detail: string; args: string[] };
type Update = () => void;

export class Work {
  private readonly abort = new AbortController();
  private reading: AbortController | undefined;
  private version = 0;
  private binding = '';
  private generation = 0;
  private confirmed = false;
  private readonly drafts = new Map<string, number>();
  private localHistory: { binding: string; messages: Message[] } | undefined;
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
  get deskStatus() {
    if (!this.confirmed || !this.location) return this.warning || '正在核对管家…';
    const location = { local: '本机', cloud: '云端', selfhost: '自托管' }[this.location];
    if (this.busy) return location + ' · 处理中';
    if (this.warning) return location + ' · ' + this.warning;
    const needsReview = this.tickets.some((t) => {
      if (t.attention || t.choices?.length || t.approvals?.some((card) => !awaitingReceipt(t, card)))
        return true;
      if (t.state === 'queued') return t.outdated === true;
      if (t.state !== 'failed' && t.state !== 'needs_review') return false;
      return (
        this.location !== 'local' ||
        t.activity?.reports?.find((report) => report.state === t.state)?.read !== true
      );
    });
    if (needsReview) return location + ' · 有工单待查看';
    if (this.tickets.some((t) => t.pendingApprovals?.length)) return location + ' · 等待审批回执';
    if (this.tickets.some((t) => t.state === 'running')) return location + ' · 工单执行中';
    if (this.tickets.some((t) => t.state === 'queued')) return location + ' · 工单排队中';
    return location + ' · 空闲';
  }
  // A new selection invalidates old actions. Drafts survive a successful recheck of the same desk.
  get epoch() {
    return this.confirmed ? this.generation : undefined;
  }
  get draftSlot() {
    return this.confirmed ? this.drafts.get(this.binding) : undefined;
  }
  private confirmTarget() {
    if (this.confirmed) return;
    this.generation++;
    if (!this.drafts.has(this.binding)) this.drafts.set(this.binding, this.generation);
    if (this.localHistory?.binding === this.binding) this.messages = this.localHistory.messages;
    this.confirmed = true;
  }
  matchesDestination(epoch: unknown) {
    return (
      vscode.workspace.isTrusted &&
      this.confirmed &&
      this.epoch === epoch &&
      this.host.location === this.location
    );
  }
  private clearTarget() {
    if (this.confirmed && this.binding.startsWith('local:'))
      this.localHistory = { binding: this.binding, messages: this.messages };
    this.confirmed = false;
    this.binding = '';
    this.messages = [];
    this.tickets = [];
    this.warning = '无法核对管家。请检查账号和 pm.location。';
  }
  private async target(signal: AbortSignal) {
    const value = await this.run(['pm', '--ide-target'], signal, true);
    if (
      !/^(local:)?[0-9a-f]{64}$/.test(value) ||
      value.startsWith('local:') !== (this.location === 'local')
    )
      throw Error('unbound');
    if (!vscode.workspace.isTrusted) throw Error('changed');
    return value;
  }
  async verify(epoch: unknown) {
    try {
      if (
        this.matchesDestination(epoch) &&
        (await this.target(this.abort.signal)) === this.binding &&
        this.matchesDestination(epoch)
      )
        return true;
    } catch {
      // Unavailable identity is never a match, even for the same location category.
    }
    if (epoch === this.epoch) {
      this.clearTarget();
      this.update();
    }
    return false;
  }
  get loading() {
    return !!this.reading;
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
  private run(args: string[], signal = this.abort.signal, inspect = false): Promise<string> {
    if (
      !vscode.workspace.isTrusted ||
      signal.aborted ||
      this.host.location !== this.location ||
      (!inspect && !this.binding)
    )
      throw Error('changed');
    return new Promise((resolve, reject) => {
      const child = execFile(
        executable(this.host.bin, 'kiana'),
        ['work', ...args],
        {
          cwd: this.host.root,
          windowsHide: true,
          timeout: args[0] === '-p' ? 600000 : 30000,
          maxBuffer: 4 * 1024 * 1024,
          signal,
          encoding: 'utf8',
          env: { ...process.env, NO_COLOR: '1', KIANA_IDE_WORK_TARGET: inspect ? undefined : this.binding },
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
  private async personal(signal = this.abort.signal) {
    const account = JSON.parse(await this.run(['home', '--json'], signal));
    if (!account.ready) return null;
    const portfolio: Portfolio = JSON.parse(await this.run(['portfolio', '--json'], signal));
    return portfolio.tickets.map((t) => ({ ...t, taskId: t.id }));
  }
  async refresh() {
    if (!vscode.workspace.isTrusted) {
      this.suspend();
      this.update();
      return;
    }
    if (this.reading || this.busy || this.abort.signal.aborted) return;
    const version = this.version;
    const read = (this.reading = new AbortController());
    const current = () => !read.signal.aborted && version === this.version;
    try {
      const next = this.host.location;
      if (this.location !== next) {
        this.location = next;
        this.clearTarget();
        this.warning = '';
        this.update();
      }
      const binding = await this.target(read.signal);
      if (!current()) return;
      if (binding !== this.binding) {
        this.clearTarget();
        this.binding = binding;
        this.warning = '';
        this.update();
      }
      const canApply = async () => {
        if (!current()) return false;
        const latest = await this.target(read.signal);
        if (!current()) return false;
        if (binding !== latest || this.binding !== binding || next !== this.host.location)
          throw Error('changed');
        return true;
      };
      if (next === 'local') {
        const list = await this.personal(read.signal);
        if ((await canApply()) && current()) {
          this.confirmTarget();
          this.tickets = list ?? [];
          this.warning = list === null ? '尚未建立个人工作台，请先在 Work 终端完成设置。' : '';
        }
      } else {
        const result = JSON.parse(await this.run(['pm', 'status', '--json'], read.signal));
        if ((await canApply()) && current()) {
          this.accept(result);
          this.confirmTarget();
        }
      }
    } catch {
      if (current()) this.clearTarget();
    } finally {
      if (this.reading === read) {
        this.reading = undefined;
        this.update();
      }
    }
  }
  private stopReading() {
    this.reading?.abort();
    this.reading = undefined;
  }
  suspend() {
    if (this.timer) clearInterval(this.timer);
    this.timer = undefined;
    this.stopReading();
    this.clearTarget();
    this.warning = '';
    if (!vscode.workspace.isTrusted) {
      this.drafts.clear();
      this.localHistory = undefined;
    }
  }
  show(active: boolean) {
    if (!active || !vscode.workspace.isTrusted || this.abort.signal.aborted) {
      this.suspend();
      this.update();
      return;
    }
    if (this.timer) clearInterval(this.timer);
    if (!this.confirmed) this.update();
    void this.refresh();
    this.timer = setInterval(() => void this.refresh(), this.location === 'local' ? 10000 : 1400);
  }
  /** True once the message is in the conversation, even if no reply comes. */
  async send(text: string) {
    const epoch = this.epoch;
    if (this.busy || !epoch) return false;
    this.busy = true;
    this.warning = '';
    this.version++;
    this.messages.push({ role: 'user', text });
    this.update();
    try {
      if (this.location === 'local') {
        const answer = await this.run(['-p', '--', text]);
        if (!(await this.verify(epoch))) return true;
        this.messages.push({ role: 'assistant', text: answer || '已交给管家。' });
        this.messages = this.messages.slice(-100);
        const tickets = await this.personal();
        if (!(await this.verify(epoch))) return true;
        this.tickets = tickets ?? [];
        if (tickets === null) this.warning = '尚未建立个人工作台，请先在 Work 终端完成设置。';
      } else {
        const result = await this.run(['pm', 'send', '--json', '--', text]);
        if (await this.verify(epoch)) this.accept(JSON.parse(result));
      }
    } catch {
      if (await this.verify(epoch))
        this.warning = '未收到管家的回复。请先核对进行中的任务，再考虑重新发送。';
    } finally {
      this.busy = false;
      this.update();
      if (this.timer && !this.confirmed) void this.refresh();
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
      if (!a.instanceId || !(a.expiresAt > Date.now())) continue;
      const detail = [
        contract,
        a.tool,
        a.reason,
        a.summary,
        a.requestId,
        a.instanceId,
        new Date(a.expiresAt).toLocaleString(),
      ].join('\n');
      if (a.allowOnce)
        options.push({
          label: '允许一次 · ' + a.tool,
          detail,
          args: ['approve', id, a.requestId, a.instanceId, '--confirm'],
        });
      options.push({
        label: '拒绝 · ' + a.tool,
        detail,
        args: ['deny', id, a.requestId, a.instanceId, '用户在 IDE 拒绝本次操作'],
      });
    }
    if (['queued', 'running'].includes(ticket.state))
      options.push({
        label: '取消派工',
        detail: contract,
        args: ['cancel', id],
      });
    return options;
  }
  async decide(choice: Decision, epoch: number) {
    if (this.busy || this.location === 'local' || !this.matchesDestination(epoch)) return;
    const current = this.tickets
      .flatMap((t) => this.decisions(t))
      .find((d) => d.detail === choice.detail && JSON.stringify(d.args) === JSON.stringify(choice.args));
    if (!current) throw Error('stale');
    this.busy = true;
    this.version++;
    this.update();
    try {
      const result = await this.run(['pm', ...current.args, '--json']);
      if (await this.verify(epoch)) this.accept(JSON.parse(result));
    } catch (error) {
      await this.verify(epoch);
      throw error;
    } finally {
      this.busy = false;
      this.update();
      if (this.timer && !this.confirmed) void this.refresh();
    }
  }
  dispose() {
    this.show(false);
    this.abort.abort();
  }
}
