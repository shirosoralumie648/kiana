import type { Dialog, Planning } from './planning';
// The webview never has a network connection. All bearer-authorized
// requests and foreground recovery live in the trusted extension host.
import { randomUUID } from 'node:crypto';
import { join, resolve } from 'node:path';
import { providerId, type Catalog } from './providers';

export const executable = (bin: string, name: string) =>
  join(bin, name + (process.platform === 'win32' ? '.exe' : ''));

export function sameRoot(a: string, b: string) {
  const key = (s: string) =>
    process.platform === 'win32'
      ? resolve(s)
          .replace(/^\\\\\?\\/, '')
          .toLowerCase()
      : resolve(s);
  return key(a) === key(b);
}

type Endpoint = { base_url: string; token: string };
interface Sidecar {
  start(path: string, root: string): Promise<void>;
  endpoint(): Promise<string>;
  stop(): Promise<void>;
}
interface Foreground {
  install(snapshot: string): void;
  receive(line: string, received: number): void;
  snapshot(): string;
}
export type Location = 'local' | 'cloud' | 'selfhost';
interface Native {
  DesktopHost: new () => Sidecar;
  Foreground: new () => Foreground;
  saveDefault(root: string, key: string, change: string, version: number): void;
  pmLocation(): Location;
}
export type Cursor = { session: string; seq: number };
export type Frame = {
  type: string;
  seq: number;
  payload?: {
    update?: string;
    delta?: string;
    role?: string;
    session_id?: string;
    tool_name?: string;
    output?: string;
    error?: { code?: string };
    aborted?: boolean;
  };
};
export type Snapshot = {
  session_id: string;
  watermark_seq: number;
  incomplete: boolean;
  planning?: Planning;
  focus: { resolution: string; focus_epoch?: number };
  active_turn: { turn_id: string; conversation_scope: object } | null;
  approvals: { binding: { approval_id: string }; status: string; decision_seq: number }[];
};
export type Active = {
  configured: boolean;
  available: boolean;
  provider?: string;
  model_id?: string;
  effective_thinking?: string;
  thinking_level?: string;
  supported_thinking_levels?: string[];
};
export type Setting = {
  key: string;
  label: string;
  description: string;
  value: boolean | string;
  disabled?: boolean;
  options?: { label: string; description: string; value: string; disabled: boolean }[];
};
export type Settings = { version: number; values: { editor: Setting[] } };
export type EnvironmentChoice = {
  runtime: string;
  id: string;
  label: string;
  source: string;
  version?: string | null;
  root: string;
  bin: string;
};
export type ProjectEnvironment = {
  trusted: boolean;
  cwd: string;
  summary: string[];
  problems: string[];
  choices: EnvironmentChoice[];
  selection_required: boolean;
  envrc_present: boolean;
  envrc_preview?: string | null;
};
export type Approval = {
  approval_id: string;
  decision_seq: number;
  status: string;
  risk: string;
  actions: string[];
  affected_resources: string[];
  args?: unknown;
  reason?: string;
  decision_scope?: object;
  payload: { truncated: boolean };
};
export type Message = {
  id?: string;
  role: 'user' | 'assistant' | 'tool';
  text: string;
  failed?: boolean;
  timestamp?: number | undefined;
  purpose?: string | undefined;
  usage?:
    | {
        input: number | undefined;
        output: number | undefined;
        cost: number | undefined;
        context: number | undefined;
        elapsed: number | undefined;
      }
    | undefined;
};
export type Entry = {
  entry_id: string;
  message: {
    role: string;
    content?:
      | string
      | { type: string; text?: string; name?: string; id?: string; arguments?: { path?: string } }[];
    toolName?: string;
    toolCallId?: string;
    isError?: boolean;
    errorMessage?: string;
    usage?: { input?: number; output?: number; cost?: { total?: number }; totalTokens?: number };
    durationMs?: number;
    elapsedMs?: number;
    contextUsage?: number;
    timestamp?: number;
  };
};

export class HostError extends Error {
  constructor(public readonly code: string) {
    super(
      (
        {
          E_CONFLICT: '操作状态已变化，可能已在另一端处理。请查看最新结果。',
          E_CAPABILITY_DENIED: '当前权限不允许此操作。',
          E_NOT_FOUND: '操作已结束或资源已移除。',
          E_UNAVAILABLE: 'Host 暂时不可用。',
          E_BUSY: '当前仍有任务正在处理。',
          E_PROVIDER_EXISTS: '上游 ID 已使用，请编辑已有上游或改用另一个 ID。',
          E_MODEL_AUTH: '未找到该上游的凭据，请检查认证方式。',
          E_MODEL_DISCOVERY: '无法拉取模型，请检查网络、地址和认证，或手动填写模型 ID。',
          E_MODEL_NOT_FOUND: '没有找到该模型。请先保存模型配置。',
          E_MODEL_CONFIG_UNREADABLE: '无法读取 models.json，请先检查配置文件。',
          E_WORKSPACE_UNTRUSTED: '信任此工作区后才能查看或修改项目环境。',
          E_INVALID_ENV_CHOICE: '这个运行时环境选择不可用，请重新识别后再选。',
        } as Record<string, string>
      )[code] ?? 'Host 未能完成此操作。请刷新后重试。',
    );
  }
}

// The command ran and there was nothing to do, so nobody needs it back.
export const settledCommand = (code: string | undefined) =>
  ['nothing_to_compact', 'already_compacted', 'compaction_cancelled'].includes(code ?? '');

/** What to tell the user when a turn failed before or after it started. */
export function runFailure(code: string | undefined, started: boolean) {
  const command = {
    nothing_to_compact: '对话还很短，不需要压缩。',
    already_compacted: '对话刚压缩过，不需要再压缩。',
    compaction_cancelled: '压缩已取消。',
    compaction_failed: '压缩没有完成，请重试。',
    handoff_incomplete: '交接内容没有生成，请重试。',
  }[code ?? ''];
  if (command) return command;
  const why = {
    no_model_selected: '还没有选好模型。',
    authentication_failed: '当前上游没有可用的凭据，请检查上游设置。',
    session_busy: '当前任务还没结束。',
    context_scope: '没能确认当前的 Work 任务，请先在终端里核对。',
  }[code ?? ''];
  return started
    ? '这一轮没有完成。' + (why ?? '请到终端里看具体原因。')
    : '这条消息没有开始处理。' + (why ?? '请重发一次，仍不行时到终端里看具体原因。');
}

export function asMessage(entry: Entry): Message[] {
  const { role, content } = entry.message;
  const blocks = Array.isArray(content) ? content : [];
  const text =
    typeof content === 'string'
      ? content
      : blocks
          .filter((block) => block.type === 'text')
          .map((block) => block.text ?? '')
          .join('\n');
  if (role === 'toolResult') {
    return [
      {
        id: entry.entry_id,
        role: 'tool',
        purpose: entry.message.toolName,
        text: text.slice(0, 16000),
        failed: entry.message.isError === true,
      },
    ];
  }
  if (role !== 'user' && role !== 'assistant') return [];
  const body =
    text ||
    (role === 'assistant' && entry.message.errorMessage
      ? '模型请求未完成。请检查上游、凭据和当前模型。'
      : '');
  const messages: Message[] = [];
  if (body) {
    const raw = entry.message;
    const usage =
      role === 'assistant'
        ? {
            input: raw.usage?.input,
            output: raw.usage?.output,
            cost: raw.usage?.cost?.total,
            elapsed: raw.durationMs ?? raw.elapsedMs,
            context: raw.contextUsage ?? raw.usage?.totalTokens,
          }
        : undefined;
    messages.push({
      id: entry.entry_id,
      role,
      text: body.slice(0, 64000),
      usage,
      timestamp: entry.message.timestamp,
    });
  }
  if (role === 'assistant') {
    for (const block of blocks.filter((block) => ['toolCall', 'tool_call'].includes(block.type))) {
      messages.push({
        id: entry.entry_id + ':tool:' + (block.id ?? messages.length),
        role: 'tool',
        purpose: block.name,
        text: typeof block.arguments?.path === 'string' ? block.arguments.path.slice(0, 4096) : '',
      });
    }
  }
  return messages;
}

const SPACE_UNVERIFIED_TAG = 'space-unverified-command';

export function displayArgs(item: Approval) {
  const notice = spaceUnverifiedNotice(item);
  if (item.payload.truncated || !item.args)
    return notice + (item.reason ? item.reason + '\n\n' : '') + '参数已隐藏或过长，无法放行。';
  const value = item.args as Record<string, unknown>;
  const body =
    Object.keys(value).length === 1 &&
    typeof value.arguments_json === 'string' &&
    item.affected_resources.some((r) => r.includes('"edit_preview_json":true'))
      ? value.arguments_json
      : JSON.stringify(value, null, 2);
  return notice ? notice + '\n\n' + body : body;
}

function spaceUnverifiedNotice(item: Approval): string {
  const scope = parseResourceScope(item.affected_resources[0]);
  const reason = typeof item.reason === 'string' ? item.reason : '';
  if (!reason.includes(SPACE_UNVERIFIED_TAG)) return '';
  const args = item.args && typeof item.args === 'object' ? (item.args as Record<string, unknown>) : {};
  const cwd = typeof scope.cwd === 'string' ? scope.cwd : '';
  const argsCommand = typeof args.command === 'string' ? args.command : '';
  const preview = typeof scope.command_preview === 'string' ? scope.command_preview : '';
  const command = argsCommand || preview;
  return [
    '无法确认会影响哪些文件：这条命令的读写范围无法静态确认，可能读写项目以外的文件。',
    cwd ? '工作目录：' + cwd : '',
    command ? '完整命令：\n' + command : '',
    '风险：高（只允许“允许一次”，不能选择以后都允许）',
  ]
    .filter(Boolean)
    .join('\n');
}

function parseResourceScope(raw: string | undefined): Record<string, unknown> {
  if (!raw) return {};
  try {
    const value: unknown = JSON.parse(raw);
    return value && typeof value === 'object' ? (value as Record<string, unknown>) : {};
  } catch {
    return {};
  }
}

export function reviewable(detail: Approval): boolean {
  return (
    detail.status === 'Pending' &&
    !detail.payload.truncated &&
    Boolean(detail.args && detail.decision_scope) &&
    detail.actions.includes('allow_once')
  );
}

function envelope(method: string, params: object) {
  return { v: 1, schema_version: 3, id: randomUUID(), method, params };
}

function validatedEndpoint(raw: string): Endpoint {
  const endpoint: Endpoint = JSON.parse(raw);
  const url = new URL(endpoint.base_url);
  if (
    url.protocol !== 'http:' ||
    url.hostname !== '127.0.0.1' ||
    !url.port ||
    url.username ||
    url.password ||
    !endpoint.token ||
    url.pathname !== '/' ||
    url.search ||
    url.hash
  ) {
    throw new HostError('E_UNAVAILABLE');
  }
  return { base_url: url.origin, token: endpoint.token };
}

export class Host {
  private readonly native: Native;
  private readonly supervisor: Sidecar;
  private readonly lifetime = new AbortController();
  private link: Endpoint | undefined;
  private space = '';
  private synced = false;
  constructor(
    readonly bin: string,
    readonly root: string,
  ) {
    this.native = require(join(bin, 'desktop.node')) as Native;
    this.supervisor = new this.native.DesktopHost();
  }
  get ready() {
    return this.synced && !this.lifetime.signal.aborted;
  }
  get location() {
    return this.native.pmLocation();
  }
  async start() {
    await this.supervisor.start(executable(this.bin, 'kiana-host'), this.root);
  }

  private async request(path: string, body?: object, stream = false, method: 'POST' | 'PUT' = 'POST') {
    const link = this.link;
    if (!link || !path.startsWith('/') || path.startsWith('//')) throw new HostError('E_UNAVAILABLE');
    const lifetime = this.lifetime.signal;
    const headers = {
      Authorization: 'Bearer ' + link.token,
      'Content-Type': 'application/json',
      Accept: stream ? 'text/event-stream' : 'application/json',
    };
    const options: RequestInit = {
      headers,
      redirect: 'error',
      signal: stream ? lifetime : AbortSignal.any([lifetime, AbortSignal.timeout(15000)]),
    };
    if (body) {
      options.method = method;
      options.body = JSON.stringify(body);
    }
    const response = await fetch(link.base_url + path, options);
    if (!response.ok) {
      const error = (await response.json().catch(() => null)) as { code?: string } | null;
      throw new HostError(error?.code ?? (response.status === 409 ? 'E_CONFLICT' : 'E_UNAVAILABLE'));
    }
    return response;
  }

  async rpc<T>(method: string, params: object = {}): Promise<T> {
    const result = (await (await this.request('/rpc', envelope(method, params))).json()) as {
      result: T;
      error?: { code: string };
    };
    if (result.error) throw new HostError(result.error.code);
    return result.result;
  }
  async planningDialogs(session: string): Promise<Dialog[]> {
    const response = await this.request('/extension/ui/pending');
    const page = (await response.json()) as { requests: Dialog[] };
    return page.requests.filter(
      (item) => item.session_id === session && encodeURIComponent(item.space_id) === this.space,
    );
  }
  async replyDialog(id: string, reply: object) {
    await this.request('/extension/ui/respond', { request_id: id, ...reply });
  }
  updatePlanning(view: Snapshot, action: string, values: object = {}) {
    return this.rpc<Planning>('session.planning.update', {
      session_id: view.session_id,
      space_id: this.space && decodeURIComponent(this.space),
      revision: view.planning?.revision,
      action,
      ...values,
    });
  }
  async project<T>(route: string, body?: object): Promise<T> {
    if (!this.space) throw new HostError('E_UNAVAILABLE');
    return (await (await this.request('/api/v1/spaces/' + this.space + '/' + route, body)).json()) as T;
  }
  async environment(cwd = '') {
    if (!this.space) throw new HostError('E_UNAVAILABLE');
    const query = cwd ? '?cwd=' + encodeURIComponent(cwd) : '';
    return (await (
      await this.request('/api/v1/spaces/' + this.space + '/environment' + query)
    ).json()) as ProjectEnvironment;
  }
  async selectEnvironment(runtime: string, choice: string | null, cwd = '') {
    if (!this.space) throw new HostError('E_UNAVAILABLE');
    return (await (
      await this.request('/api/v1/spaces/' + this.space + '/environment/select', {
        runtime,
        choice,
        cwd,
      })
    ).json()) as ProjectEnvironment;
  }
  async writes(since = 0) {
    type Write = {
      type: string;
      space_id: string;
      op: string;
      path: string;
      seq: number;
      etag?: string;
      source?: string;
    };
    const page = (await (await this.request('/events/latest?limit=512')).json()) as { events: Write[] };
    const edits = new Map<string, string>();
    let seq = 0;
    for (const item of page.events) {
      seq = Math.max(seq, item.seq);
      if (
        item.seq <= since ||
        item.type !== 'workspace.fs_changed' ||
        encodeURIComponent(item.space_id) !== this.space
      )
        continue;
      if (item.source === 'agent' && item.etag && ['write', 'edit', 'create'].includes(item.op))
        edits.set(item.path, item.etag);
      else edits.delete(item.path);
    }
    return { seq, edits };
  }
  async snapshot() {
    const view = await this.rpc<Snapshot>('foreground.snapshot');
    if (!this.space) return view;
    const planning = await this.rpc<Planning>('session.planning.get', {
      session_id: view.session_id,
      space_id: decodeURIComponent(this.space),
    }).catch(() => undefined);
    return planning ? { ...view, planning } : view;
  }
  async history(session_id: string) {
    const page = await this.rpc<{ items: Entry[] }>('sessions.messages', { session_id, limit: 100 });
    return page.items;
  }
  async active() {
    return (await (await this.request('/api/v1/models/active')).json()) as Active;
  }
  async catalog() {
    return (await (await this.request('/api/v1/models')).json()) as Catalog;
  }
  async editProvider(id: string, patch: object, create = false) {
    if (!this.ready) throw new HostError('E_UNAVAILABLE');
    return (await (
      await this.request(
        '/api/v1/providers/' + encodeURIComponent(providerId(id)),
        patch,
        false,
        create ? 'POST' : 'PUT',
      )
    ).json()) as Catalog;
  }
  async discover(id: string) {
    if (!this.ready) throw new HostError('E_UNAVAILABLE');
    return (await (
      await this.request('/api/v1/providers/' + encodeURIComponent(providerId(id)) + '/discover', {})
    ).json()) as { offline: boolean };
  }
  async models() {
    const result = await this.catalog();
    return result.models
      .filter((m) => m.configured && m.modelType === 'chat')
      .map((m) => ({
        provider: m.provider,
        id: m.id,
        label: m.displayName || m.id,
        description: m.provider + ' / ' + m.id,
        detail: [
          m.api,
          m.contextWindow ? '上下文 ' + m.contextWindow : '',
          m.maxOutputTokens ? '最大输出 ' + m.maxOutputTokens : '',
        ]
          .filter(Boolean)
          .join(' · '),
      }));
  }
  async selectModel(provider: string, model_id: string, thinking_level?: string) {
    if (!this.ready) throw new HostError('E_UNAVAILABLE');
    return (await (
      await this.request('/api/v1/models/active', { provider, model_id, thinking_level }, false, 'PUT')
    ).json()) as Active;
  }
  settings() {
    return this.rpc<Settings>('config.get', { key: 'editor' });
  }
  save(key: string, value: string | boolean, version: number) {
    this.native.saveDefault(this.root, key, JSON.stringify(value), version);
  }
  async approvals(view: Snapshot) {
    const list: Approval[] = [];
    for (const item of view.approvals) {
      if (item.status !== 'Pending') continue;
      const result = await this.rpc<{ view: { data: Approval } }>('detail.read', {
        kind: 'approval',
        id: item.binding.approval_id,
      });
      if (result.view.data.status === 'Pending') list.push(result.view.data);
    }
    return list;
  }
  decide(item: Approval, allow: boolean) {
    if (!this.ready || (allow ? !reviewable(item) : !item.actions.includes('deny')))
      throw new HostError('E_CONFLICT');
    return this.rpc('approval.decide', {
      approval_id: item.approval_id,
      decision_seq: item.decision_seq,
      decision: allow ? 'allow_once' : 'deny',
      scope: item.decision_scope,
      idempotency_key: randomUUID(),
    });
  }
  prompt(view: Snapshot, text: string) {
    if (!this.ready || view.incomplete || view.active_turn || view.focus.resolution !== 'none')
      throw new HostError('E_CONFLICT');
    return this.rpc<{ turn_id: string; accepted_seq: number }>('session.prompt', {
      session_id: view.session_id,
      text,
      attachments: [],
      expected_focus_epoch: view.focus.focus_epoch ?? 0,
      idempotency_key: randomUUID(),
    });
  }
  interrupt(view: Snapshot) {
    if (!this.ready || !view.active_turn) throw new HostError('E_CONFLICT');
    return this.rpc('session.interrupt', {
      session_id: view.session_id,
      expected_turn_id: view.active_turn.turn_id,
      expected_scope: view.active_turn.conversation_scope,
      idempotency_key: randomUUID(),
    });
  }

  // HTTP hosts can restart with the same journal but a fresh event counter.
  // A cursor belongs to one session. History, approval state and turn fences
  // always come from the latest snapshot, never inferred from cached text.
  async watch(
    cursor: Cursor | undefined,
    connected: (view: Snapshot) => Promise<void>,
    frame: (event: Frame, cursor: Cursor) => void,
    lost: () => void,
  ) {
    const { signal } = this.lifetime;
    let delay = 250;
    while (!signal.aborted) {
      try {
        this.link = validatedEndpoint(await this.supervisor.endpoint());
        const hello = await this.rpc<{ protocol: number }>('hello', {
          protocol: { min: 1, max: 1 },
          protocol_schema: { min: 3, max: 3 },
          client: { purpose: 'daemon-rpc' },
        });
        if (hello.protocol !== 1) throw new HostError('E_UNAVAILABLE');
        const spaces = (await (await this.request('/api/v1/spaces')).json()) as {
          space_id: string;
          root_path: string;
        }[];
        const project = spaces.find((s) => sameRoot(s.root_path, this.root));
        if (!project) throw new HostError('E_NOT_FOUND');
        this.space = encodeURIComponent(project.space_id);
        const view = await this.snapshot();
        const state = new this.native.Foreground();
        state.install(JSON.stringify(view));
        const since =
          cursor?.session === view.session_id && cursor.seq <= view.watermark_seq
            ? cursor.seq
            : view.watermark_seq;
        const response = await this.request(
          '/rpc?stream=1',
          envelope('sessions.subscribe', {
            session_id: view.session_id,
            since,
          }),
          true,
        );
        if (!response.body) throw new HostError('E_UNAVAILABLE');
        const reader = response.body.getReader();
        try {
          this.synced = true;
          await connected(view);
          delay = 250;
          const decoder = new TextDecoder();
          let carry = '';
          for (;;) {
            const part = await reader.read();
            if (part.done) break;
            carry += decoder.decode(part.value, { stream: true });
            const lines = carry.split('\n');
            carry = lines.pop()!;
            if (carry.length > 8_388_608) throw new HostError('E_UNAVAILABLE');
            for (const line of lines) {
              if (!line.startsWith('data: ')) continue;
              const raw = line.slice(6);
              const event = JSON.parse(raw) as Frame & { error?: unknown; kind?: string };
              if (event.error) throw new HostError('E_CONFLICT');
              if (event.kind !== 'event') continue;
              state.receive(raw + '\n', Date.now());
              const watermark = JSON.parse(state.snapshot()) as Snapshot;
              if (event.type === 'server.heartbeat' || event.seq <= view.watermark_seq) continue;
              cursor = { session: view.session_id, seq: watermark.watermark_seq };
              frame(event, cursor);
            }
          }
        } finally {
          await reader.cancel().catch(() => {});
        }
      } catch {
        // Reconnect with a full snapshot on gaps, a changed endpoint, a
        // malformed stream, or a stale cursor. Never retry a mutation.
        cursor = undefined;
      }
      this.synced = false;
      this.link = undefined;
      if (signal.aborted) break;
      lost();
      await new Promise((resolve) => setTimeout(resolve, delay));
      delay = Math.min(delay * 2, 5000);
    }
  }

  async restart() {
    this.synced = false;
    await this.supervisor.stop();
    if (!this.lifetime.signal.aborted) await this.start();
  }

  async stop() {
    this.lifetime.abort();
    this.synced = false;
    await this.supervisor.stop();
  }
}

/** Aggregate only observed usage, marking partial totals when any call omitted it. */
export function withTurnUsage(rows: Message[]): Message[] {
  let start = -1;
  const result = [...rows];
  const close = (end: number) => {
    if (start < 0) return;
    const calls = result.slice(start + 1, end).filter((row) => row.role === 'assistant');
    const last = calls.at(-1);
    if (!last?.usage) return;
    const sum = (key: 'input' | 'output' | 'cost' | 'elapsed') => {
      const values = calls.map((row) => row.usage?.[key]);
      return values.every((value): value is number => typeof value === 'number' && Number.isFinite(value))
        ? values.reduce((total, value) => total + value, 0)
        : undefined;
    };
    const position = result.lastIndexOf(last, end - 1);
    result[position] = {
      ...last,
      usage: {
        input: sum('input'),
        output: sum('output'),
        cost: sum('cost'),
        elapsed:
          last.timestamp !== undefined && result[start]?.timestamp !== undefined
            ? Math.max(0, last.timestamp - result[start].timestamp!)
            : sum('elapsed'),
        context: last.usage.context,
      },
    };
  };
  for (const [index, row] of rows.entries()) {
    if (row.role === 'user') {
      close(index);
      start = index;
    }
  }
  close(rows.length);
  return result;
}
