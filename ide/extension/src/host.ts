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
  payload?: { update?: string; delta?: string; role?: string; session_id?: string; tool_name?: string };
};
export type Snapshot = {
  session_id: string;
  watermark_seq: number;
  incomplete: boolean;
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
export type Approval = {
  approval_id: string;
  decision_seq: number;
  status: string;
  risk: string;
  actions: string[];
  affected_resources: string[];
  args?: unknown;
  decision_scope?: object;
  payload: { truncated: boolean };
};
export type Message = { role: 'user' | 'assistant'; text: string };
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
        } as Record<string, string>
      )[code] ?? 'Host 未能完成此操作。请刷新后重试。',
    );
  }
}

export function asMessage(entry: Entry): Message[] {
  const { role, content } = entry.message;
  if (role !== 'user' && role !== 'assistant') return [];
  const text =
    typeof content === 'string'
      ? content
      : (content ?? [])
          .filter((x) => x.type === 'text')
          .map((x) => x.text)
          .join('\n');
  const body =
    text ||
    (role === 'assistant' && entry.message.errorMessage
      ? '模型请求未完成。请检查上游、凭据和当前模型。'
      : '');
  return body ? [{ role, text: body.slice(0, 64000) }] : [];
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
  async project<T>(route: string, body?: object): Promise<T> {
    if (!this.space) throw new HostError('E_UNAVAILABLE');
    return (await (await this.request('/api/v1/spaces/' + this.space + '/' + route, body)).json()) as T;
  }
  async writes(since = 0) {
    type Write = { type: string; space_id: string; op: string; path: string; seq: number; etag?: string };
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
      if (item.etag && ['write', 'edit', 'create'].includes(item.op)) edits.set(item.path, item.etag);
      else edits.delete(item.path);
    }
    return { seq, edits };
  }
  snapshot() {
    return this.rpc<Snapshot>('foreground.snapshot');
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
    return this.rpc<{ turn_id: string }>('session.prompt', {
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
