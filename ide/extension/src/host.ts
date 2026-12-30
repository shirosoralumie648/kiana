import type { Dialog, Planning } from './planning';
import type { ProvenanceResponse, RecordResponse, RecordStepResponse } from './record';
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
    from?: string;
    to?: string;
    reason?: string;
    attempts?: number;
    warning?: string;
  };
};
export type Interruption = {
  v: number;
  last_message: string;
  user_id: string;
  original: string;
  has_images: boolean;
  partial?: string | null;
  steps?: { tool: string; state: string; summary: string }[];
};
export type RecoverResult = {
  accepted: boolean;
  action: string;
  has_images: boolean;
  applied: boolean;
  turn_id?: string | null;
  draft?: string | null;
  last_message?: string | null;
};
export type SessionHeader = {
  session_id: string;
  name?: string | null;
  created_at_ms?: number;
  updated_at_ms?: number;
};
export type ContextUsage = {
  tokens: number;
  context_window?: number;
  contextWindow?: number;
  percent: number;
};
export type SessionStats = {
  sessionId?: string;
  userMessages?: number;
  assistantMessages?: number;
  toolCalls?: number;
  toolResults?: number;
  totalMessages?: number;
  tokens?: { input?: number; output?: number; cacheRead?: number; cacheWrite?: number; total?: number };
  cost?: number;
  contextUsage?: ContextUsage | null;
};
export type Snapshot = {
  session_id: string;
  watermark_seq: number;
  incomplete: boolean;
  planning?: Planning;
  interruption?: Interruption | null;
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
export type RuleOrigin = 'project' | 'global' | 'claude';
export type RuleInfo = {
  path: string;
  origin: RuleOrigin;
  patterns: string[];
  eager: boolean;
  bytes: number;
};
export type RuleDiagnostic = { file: string; line: number | null; message: string };
export type RuleList = { rules: RuleInfo[]; diagnostics: RuleDiagnostic[] };
export type SavedRule = { path: string; etag: string };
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
export type PromptAttachment = { attachment_ref: string; media_type: string };
export type ModelInfo = { provider: string; id: string; name?: string; input: string[] };
export type SessionModelInfo = {
  model: ModelInfo | null;
  visionModels: { provider: string; id: string; name: string }[];
};
export type Message = {
  id?: string;
  role: 'user' | 'assistant' | 'tool';
  text: string;
  failed?: boolean;
  timestamp?: number | undefined;
  purpose?: string | undefined;
  images?: { entryId: string; blockIndex: number; dataUrl?: string; note?: string }[];
  imageNotice?: string;
  canSwitchVision?: boolean;
  errorText?: string;
  errorDetail?: string;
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
      | {
          type: string;
          text?: string;
          name?: string;
          id?: string;
          data?: string;
          mimeType?: string;
          arguments?: { path?: string };
        }[];
    toolName?: string;
    toolCallId?: string;
    isError?: boolean;
    errorMessage?: string;
    rawStopReason?: string;
    usage?: { input?: number; output?: number; cost?: { total?: number }; totalTokens?: number };
    durationMs?: number;
    elapsedMs?: number;
    contextUsage?: number;
    timestamp?: number;
  };
};

function humanDetail(value: unknown): string | undefined {
  const cleaned = safeReason(value);
  if (!cleaned) return undefined;
  if (/^[a-z0-9_:-]+$/.test(cleaned)) return undefined;
  return cleaned;
}

export class HostError extends Error {
  constructor(
    public readonly code: string,
    detail?: string,
  ) {
    super(
      humanDetail(detail) ||
        (
          {
            E_CONFLICT: '操作状态已变化，可能已在另一端处理。请查看最新结果。',
            E_CAPABILITY_DENIED: '当前权限不允许此操作。',
            E_NOT_FOUND: '操作已结束或资源已移除。',
            E_UNAVAILABLE: 'Host 暂时不可用。',
            E_BUSY: '当前仍有任务正在处理。',
            E_SESSION_BUSY: '当前仍有任务正在处理。',
            E_PROVIDER_EXISTS: '上游 ID 已使用，请编辑已有上游或改用另一个 ID。',
            E_MODEL_AUTH: '未找到该上游的凭据，请检查认证方式。',
            E_MODEL_DISCOVERY: '无法拉取模型，请检查网络、地址和认证，或手动填写模型 ID。',
            E_MODEL_NOT_FOUND: '没有找到该模型。请先保存模型配置。',
            E_MODEL_CONFIG_UNREADABLE: '无法读取 models.json，请先检查配置文件。',
            E_WORKSPACE_UNTRUSTED: '信任此工作区后才能查看或修改项目环境。',
            E_INVALID_ENV_CHOICE: '这个运行时环境选择不可用，请重新识别后再选。',
          } as Record<string, string>
        )[code] ||
        'Host 未能完成此操作。请刷新后重试。',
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

function safeReason(value: unknown): string | undefined {
  if (typeof value !== 'string') return undefined;
  const cleaned = value
    .replace(/[\u0000-\u001f\u007f-\u009f]/g, '')
    .replace(/\s+/g, ' ')
    .trim()
    .slice(0, 200);
  return cleaned || undefined;
}

// Mirror crates/kiana-core/src/provider_diagnostic.rs: status digits must sit in
// the leading header, never inside a port, model name or JSON body.
export function httpStatusOf(raw: string): number | undefined {
  const trimmed = raw.trimStart();
  if (trimmed.startsWith('{')) {
    try {
      const obj = JSON.parse(trimmed);
      const code = obj?.error?.code ?? obj?.code;
      if (typeof code === 'number' && Number.isInteger(code) && code >= 100 && code <= 599) return code;
      return undefined;
    } catch {
      return undefined;
    }
  }
  const leading = (raw.split(/[{[\n]/)[0] ?? '').trim();
  const words = leading.split(/\s+/).filter(Boolean);
  const prior = words.slice(0, 8);
  for (let n = 0; n < prior.length; n++) {
    const digits = (prior[n] ?? '').replace(/^[:,().]+|[:,().]+$/g, '');
    if (
      n !== 0 &&
      !words
        .slice(0, n)
        .some((w) =>
          ['api', 'error', 'http', 'status', 'response', 'code', 'failed'].includes(
            w.toLowerCase().replace(/^:+|:+$/g, ''),
          ),
        )
    ) {
      continue;
    }
    if (digits.length === 3 && /^\d{3}$/.test(digits) && Number(digits) <= 65535) return Number(digits);
  }
  return undefined;
}

function bedrockStatus(lower: string): number | undefined {
  if (
    ['unrecognizedclientexception', 'invalidclienttokenid', 'expiredtokenexception'].some((n) =>
      lower.includes(n),
    )
  )
    return 401;
  if (['accessdeniedexception', 'accessdenied'].some((n) => lower.includes(n))) return 403;
  if (
    ['throttlingexception', 'throttling error', 'toomanyrequestsexception', 'rate exceeded'].some((n) =>
      lower.includes(n),
    )
  )
    return 429;
  return undefined;
}

function effectiveStatusOf(raw: string): number | undefined {
  return httpStatusOf(raw) ?? bedrockStatus(raw.toLowerCase());
}

function hasWord(lower: string, word: string): boolean {
  const re = new RegExp(`(^|[^a-z0-9_])${word.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}($|[^a-z0-9_])`);
  return re.test(lower);
}

export function isVisionCapabilityError(raw: string): boolean {
  const code = effectiveStatusOf(raw);
  if (code === 401 || code === 403 || code === 429) return false;
  if (raw.includes('manifest:vision') || raw.includes('adapter:vision')) return true;
  const lower = raw.toLowerCase();
  const sizeIssue = ['dimension', 'pixel', 'resolution', 'image size', 'too large', 'file size'].some((w) =>
    lower.includes(w),
  );
  return (
    !sizeIssue &&
    (lower.includes('does not support') || lower.includes('unsupported')) &&
    (lower.includes('image') || lower.includes('vision'))
  );
}

function quotaWindow(message: string): string | undefined {
  if (message.startsWith('Kiana Cloud ')) {
    const rest = message.slice('Kiana Cloud '.length);
    const at = rest.indexOf(' quota reached (HTTP 429)');
    if (at >= 0) {
      const name = rest.slice(0, at);
      const mapped =
        name === 'daily'
          ? '今日请求'
          : name === 'five-hour'
            ? '当前五小时'
            : name === 'weekly'
              ? '本周'
              : name === 'monthly'
                ? '本月'
                : undefined;
      if (mapped) return mapped;
    }
  }
  if (message.includes('kiana_daily_limit') || message.includes('Kiana 托管模型今日请求额度已用完')) {
    return '今日请求';
  }
  return undefined;
}

export function kianaQuotaHint(message: string): string | undefined {
  const window = quotaWindow(message);
  if (!window) return undefined;
  return `Kiana 托管模型${window}额度已用完。运行 kiana devices usage 查看用量，或换用自己的上游。`;
}

function isBalanceError(code: number | undefined, lower: string): boolean {
  return (
    code === 402 ||
    [
      'insufficient balance',
      'insufficient_balance',
      'payment required',
      'credit balance',
      'available balance',
      'out of budget',
      'billing',
    ].some((word) => lower.includes(word))
  );
}

function isQuotaError(code: number | undefined, lower: string): boolean {
  const phrase = [
    'insufficient_quota',
    'insufficient quota',
    'quota exceeded',
    'quota_exceeded',
    'quota exhausted',
    'quota_exhausted',
    'quota reached',
    'quota_reached',
    'quota depleted',
    'quota_depleted',
  ].some((word) => lower.includes(word));
  return phrase && (code === undefined || code === 429 || code === 402 || code === 403);
}

function isContentBlocked(message: string): boolean {
  const code = effectiveStatusOf(message);
  if (code !== 400 && code !== 403 && code !== 451) return false;
  const lower = message.toLowerCase();
  return [
    'content policy',
    'content filter',
    'content_filter',
    'moderation',
    'safety',
    'blocked',
    'inappropriate',
    'policy violation',
  ].some((word) => lower.includes(word));
}

function isRegionRestricted(message: string): boolean {
  const code = effectiveStatusOf(message);
  if (code !== 403 && code !== 451) return false;
  const lower = message.toLowerCase();
  return ['region', 'country', 'geographic', 'unsupported location', 'unsupported_country'].some((word) =>
    lower.includes(word),
  );
}

function isContextError(code: number | undefined, lower: string): boolean {
  if (code !== undefined && code !== 400 && code !== 413 && code !== 422) return false;
  return [
    'context window',
    'context_window',
    'context length',
    'context_length',
    'too many tokens',
    'maximum context',
    'max context',
    'prompt is too long',
  ].some((word) => lower.includes(word));
}

function isOfflineError(code: number | undefined, lower: string): boolean {
  return (
    code === 404 ||
    [
      'model not found',
      'no such model',
      'model does not exist',
      'decommissioned',
      'deprecated',
      'model_not_found',
    ].some((word) => lower.includes(word))
  );
}

function isNetworkError(code: number | undefined, lower: string, raw: string): boolean {
  if (code !== undefined) return false;
  if (lower.includes('aborted')) return false;
  return (
    [
      'timed out',
      'timeout',
      'connection refused',
      'refused connection',
      'connection reset',
      'reset by peer',
      'dns',
      'error sending request',
      'network error',
      'network is unreachable',
      'tls certificate',
      'tls negotiation',
      'broken pipe',
      'unexpected eof',
      'stream ended',
      'ended without',
      'without finish_reason',
      'stream disconnected',
      'connection closed',
      'socket hang up',
      'other side closed',
      'lost connection',
      'fetch failed',
      'getaddrinfo',
      'enotfound',
      'eai_again',
      'upstream connect',
      'reset before headers',
      'pending stream canceled',
      'http2 stream failed',
    ].some((word) => lower.includes(word)) || raw.includes('Target endpoint ')
  );
}

function isOverloadError(message: string): boolean {
  const lower = message.trim().toLowerCase();
  let previous = '';
  let status: number | undefined;
  for (const word of lower.split(/[\s():,{}[\]"]+/).filter(Boolean)) {
    const prefix = previous;
    previous = word;
    if (
      word.length === 3 &&
      (['', 'error', 'status', 'code', 'statuscode', 'status_code', 'http'].includes(prefix) ||
        prefix.startsWith('http/')) &&
      /^\d{3}$/.test(word)
    ) {
      const parsed = Number(word);
      if (parsed >= 400 && parsed <= 599) {
        status = parsed;
        break;
      }
    }
  }
  if (status === 529) return true;
  if (status === 429 || status === 503) return false;
  return lower.includes('overloaded');
}

function imageRejected(code: number | undefined, lower: string): boolean {
  return (
    (code === 400 || code === 415 || code === 422) && (lower.includes('image') || lower.includes('vision'))
  );
}

function modalityUnsupported(code: number | undefined, lower: string): boolean {
  if (code !== undefined && code !== 400 && code !== 415 && code !== 422) return false;
  const modality =
    ['audio', 'sound', 'voice', 'pdf', 'attachment', 'modality'].some((w) => lower.includes(w)) ||
    hasWord(lower, 'file');
  const rejected = ['not support', 'unsupported', 'not allowed', 'invalid', 'cannot process'].some((w) =>
    lower.includes(w),
  );
  return modality && rejected;
}

function invalidRequestReason(code: number | undefined): string | undefined {
  if (code === 400 || code === 415 || code === 422) {
    return `模型拒绝了本次请求的内容或参数（HTTP ${code}）；请调整输入或换用其他模型后重试。`;
  }
  if (code === 404) {
    return '这个模型在上游不存在，或者服务地址不对（HTTP 404）；请换一个模型，或检查服务地址。';
  }
  if (code !== undefined && code >= 500 && code <= 599) {
    return `模型服务返回错误（HTTP ${code}）；请确认服务可用后重试，或换用其他模型。`;
  }
  if (code !== undefined) {
    return `模型服务返回错误（HTTP ${code}）；请稍后重试或换用其他模型。`;
  }
  return undefined;
}

// Mirror kiana_ai::provider_failure::diagnose and explain so the IDE, Agent TUI
// and script mode tell the user the same thing for the same provider failure.
export function describeModelError(raw: string): string {
  const code = effectiveStatusOf(raw);
  const lower = raw.toLowerCase();
  const aborted = lower.includes('aborted');
  const quota = kianaQuotaHint(raw);
  if (quota) return quota;
  if (isBalanceError(code, lower)) return '账户余额不足，无法继续请求；请充值或换用其他模型。';
  if (isQuotaError(code, lower)) return '请求额度已用完，请等待额度重置或换用其他模型。';
  if (isContentBlocked(raw)) {
    return '请求内容被服务方拦截，可能触发了内容安全限制；请修改内容后重试或换用其他模型。';
  }
  if (isRegionRestricted(raw)) return '当前地区不支持这个模型或服务；请换用其他模型或服务地址。';
  if (isContextError(code, lower)) {
    return '当前对话太长，超过了模型上下文；请压缩上下文或换用上下文更大的模型。';
  }
  if (isOfflineError(code, lower)) {
    if (code === 404) {
      return '这个模型在上游不存在，或者服务地址不对（HTTP 404）；请换一个模型，或检查服务地址。';
    }
    return '这个模型已下线或在上游不存在；请换用其他模型。';
  }
  if (code === 401 || code === 403) return '密钥无效或没有权限；请重新填写 API 密钥后重试。';
  if (isVisionCapabilityError(raw)) {
    return '当前模型不支持图片输入；历史中的原图已保留，换用支持图片的模型后重试。';
  }
  if (imageRejected(code, lower)) return IMAGE_REJECTED_TEXT;
  if (modalityUnsupported(code, lower)) {
    return '当前模型不支持该附件类型（如声音或文件）；对话中的内容已保留，可换用支持该类型的模型或改用文字描述后重试。';
  }
  if (code === 429) return '上游限流，请稍后重试或换用其他模型。';
  if (isOverloadError(raw)) return '模型服务当前过载，请稍后重试或换用其他模型。';
  if (code !== undefined && code >= 500 && code <= 599) {
    return '模型服务持续出错，请稍后重试或换用其他模型。';
  }
  if (isNetworkError(code, lower, raw)) {
    return '无法连接到模型服务，请检查网络、代理和服务地址后重试。';
  }
  if (aborted) return sanitizedModelFallback(raw);
  const invalid = invalidRequestReason(code);
  if (invalid) return invalid;
  return sanitizedModelFallback(raw);
}

const IMAGE_REJECTED_TEXT =
  '当前模型或上游拒绝了图片输入；原图已保留，可换用支持图片的模型重试，或调整图片尺寸/格式后重试。';

/** 脱敏并截断原始失败信息，只作为“错误详情”展示。 */
export function sanitizeModelDetail(message: string): string {
  const cleaned = message.replace(/[\u0000-\u001f\u007f-\u009f]/g, ' ');
  const cBraces = [cleaned.indexOf('{'), cleaned.indexOf('[')].filter((n) => n >= 0);
  const cCut = cBraces.length ? Math.min(...cBraces) : cleaned.length;
  const tokens = cleaned.slice(0, cCut).split(/\s+/).filter(Boolean);
  const kept: string[] = [];
  let i = 0;
  while (i < tokens.length) {
    const token = tokens[i] ?? '';
    const t = token.replace(/^["'()[\]<>{};,]+|["'()[\]<>{};,]+$/g, '');
    const tl = t.toLowerCase();
    if (tl === 'bearer' || tl === 'bearer:') {
      kept.push('Bearer ***');
      i += 2;
      continue;
    }
    if (tl.startsWith('bearer:') || tl.startsWith('bearer=')) {
      kept.push('Bearer ***');
    } else if (tl.includes('sk-')) {
      kept.push('sk-***');
    } else if (
      ['ghp_', 'gho_', 'ghs_', 'github_pat_', 'aizasy', 'xoxb-', 'xoxp-'].some((p) => tl.includes(p))
    ) {
      kept.push('***');
    } else if (
      ['api_key', 'apikey', 'token=', 'secret=', 'password='].some((p) => tl.includes(p)) ||
      hasWord(tl, 'key=')
    ) {
      kept.push('***');
    } else {
      kept.push(token);
    }
    i++;
  }
  const joined = kept.join(' ');
  const braces = [joined.indexOf('{'), joined.indexOf('[')].filter((n) => n >= 0);
  const cut = braces.length ? Math.min(...braces) : joined.length;
  const trimmed = joined.slice(0, cut).trimEnd();
  const head = Array.from(trimmed).slice(0, 120).join('').trim();
  return head || '模型请求未完成';
}

function sanitizedModelFallback(message: string): string {
  return `${sanitizeModelDetail(message)}；请根据上述原因调整后重试，或换用其他模型`;
}

export function asMessage(entry: Entry): Message[] {
  const { role, content } = entry.message;
  const blocks = Array.isArray(content) ? content : [];
  const imageRefs = blocks
    .map((block, index) => ({ block, index }))
    .filter(({ block }) => block.type === 'image');
  const images = imageRefs.map(({ index }) => ({ entryId: entry.entry_id, blockIndex: index }));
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
        ...(imageRefs.length ? { images } : {}),
      },
    ];
  }
  if (role !== 'user' && role !== 'assistant') return [];
  const loopStopError =
    role === 'assistant' && entry.message.rawStopReason === 'loopDetected' && entry.message.errorMessage
      ? String(entry.message.errorMessage)
      : '';
  const modelError =
    role === 'assistant' && !loopStopError && entry.message.errorMessage
      ? String(entry.message.errorMessage)
      : '';
  const errorText = modelError ? describeModelError(modelError) : '';
  const errorDetail = modelError ? sanitizeModelDetail(modelError) : '';
  const body = loopStopError || text || errorText;
  const messages: Message[] = [];
  if (body || imageRefs.length > 0) {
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
    const msg: Message = {
      id: entry.entry_id,
      role,
      text: body.slice(0, 64000),
      usage,
      timestamp: entry.message.timestamp,
    };
    if (imageRefs.length) msg.images = images;
    if (errorText) {
      if (text) msg.errorText = errorText;
      msg.errorDetail = errorDetail;
    }
    messages.push(msg);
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
  const preview = body === value.arguments_json ? editLines(body) : '';
  return [notice, preview, preview ? '完整原始参数：\n' + body : body].filter(Boolean).join('\n\n');
}

// The raw JSON remains visible and is still required reading before approval.
// Quoted lines make whitespace and control characters unambiguous.
function editLines(raw: string): string {
  try {
    const args: unknown = JSON.parse(raw);
    if (!args || typeof args !== 'object' || Array.isArray(args)) return '';
    const value = args as Record<string, unknown>;
    const quote = (line: string) =>
      JSON.stringify(line).replace(/[\p{Cc}\p{Cf}\u2028\u2029]/gu, (char) => {
        const point = char.codePointAt(0)!;
        return point <= 0xffff
          ? '\\u' + point.toString(16).padStart(4, '0')
          : '\\u{' + point.toString(16) + '}';
      });
    const lines = (label: string, text: string) =>
      text
        .split('\n')
        .map((line) => label + ' ' + quote(line))
        .join('\n');
    if (typeof value.content === 'string') return '写入内容（逐行预览）：\n' + lines('+', value.content);
    if (!Array.isArray(value.edits) || !value.edits.length) return '';
    const edits = value.edits.map((edit: unknown) => {
      if (!edit || typeof edit !== 'object' || Array.isArray(edit)) return '';
      const pair = edit as Record<string, unknown>;
      if (typeof pair.oldText !== 'string' || typeof pair.newText !== 'string') return '';
      return lines('-', pair.oldText) + '\n' + lines('+', pair.newText);
    });
    return edits.every(Boolean) ? '编辑内容（逐行预览，非完整文件差异）：\n' + edits.join('\n\n') : '';
  } catch {
    return '';
  }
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
  private initializing = false;
  private syncEpoch = 0;
  private resyncController: AbortController | undefined;
  private pendingResync:
    | { accepts: (session: string) => boolean; finish: (ok: boolean) => void }
    | undefined;
  constructor(
    readonly bin: string,
    readonly root: string,
  ) {
    this.native = require(join(bin, 'desktop.node')) as Native;
    this.supervisor = new this.native.DesktopHost();
  }
  get readable() {
    return this.synced && !this.lifetime.signal.aborted;
  }
  get ready() {
    return this.readable && !this.initializing;
  }
  get syncVersion() {
    return this.syncEpoch;
  }
  get location() {
    return this.native.pmLocation();
  }
  async start() {
    await this.supervisor.start(executable(this.bin, 'kiana-host'), this.root);
  }

  private async request(
    path: string,
    body?: object,
    stream = false,
    method: 'POST' | 'PUT' = 'POST',
    signal?: AbortSignal,
  ) {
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
      signal: signal ?? (stream ? lifetime : AbortSignal.any([lifetime, AbortSignal.timeout(15000)])),
    };
    if (body) {
      options.method = method;
      options.body = JSON.stringify(body);
    }
    const response = await fetch(link.base_url + path, options);
    if (!response.ok) {
      const error = (await response.json().catch(() => null)) as {
        code?: string;
        error?: { code?: string; data?: { reason?: unknown } };
        data?: { reason?: unknown };
      } | null;
      const code =
        error?.error?.code ?? error?.code ?? (response.status === 409 ? 'E_CONFLICT' : 'E_UNAVAILABLE');
      throw new HostError(code, safeReason(error?.error?.data?.reason ?? error?.data?.reason));
    }
    return response;
  }

  async rpc<T>(method: string, params: object = {}): Promise<T> {
    const result = (await (await this.request('/rpc', envelope(method, params))).json()) as {
      result: T;
      error?: { code: string; data?: { reason?: unknown } };
    };
    if (result.error) throw new HostError(result.error.code, safeReason(result.error.data?.reason));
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
  // Session-scoped model queries/switches never touch the saved default model.
  // space_id is omitted because the Host gateway already routes these to the
  // initial space and model.rs rejects unknown parameters.
  sessionModel(sessionId: string): Promise<SessionModelInfo> {
    return this.rpc<SessionModelInfo>('session.model.get', { session_id: sessionId });
  }
  setSessionModel(sessionId: string, provider: string, id: string) {
    return this.rpc<{
      model: ModelInfo | null;
      previous: { provider: string; id: string } | null;
    }>('session.model.set', { session_id: sessionId, provider, id });
  }
  imagePreview(sessionId: string, entryId: string, blockIndex: number) {
    return this.rpc<{
      status: string;
      dataUrl?: string;
      reason?: string;
      width?: number;
      height?: number;
      originalWidth?: number;
      originalHeight?: number;
    }>('session.image.preview', { session_id: sessionId, entry_id: entryId, block_index: blockIndex });
  }
  async project<T>(route: string, body?: object): Promise<T> {
    if (!this.space) throw new HostError('E_UNAVAILABLE');
    return (await (await this.request('/api/v1/spaces/' + this.space + '/' + route, body)).json()) as T;
  }
  rules() {
    return this.project<RuleList>('rules');
  }
  saveRule(request: { name: string; content: string; paths: string[] }) {
    return this.project<SavedRule>('rules', request);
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
  async record(session_id: string): Promise<RecordResponse> {
    if (!this.space) throw new HostError('E_UNAVAILABLE');
    const query = '?session_id=' + encodeURIComponent(session_id);
    return (await (
      await this.request('/api/v1/spaces/' + this.space + '/record' + query)
    ).json()) as RecordResponse;
  }
  async recordStep(session_id: string, entry_id: string): Promise<RecordStepResponse> {
    if (!this.space) throw new HostError('E_UNAVAILABLE');
    const query = '?session_id=' + encodeURIComponent(session_id) + '&step=' + encodeURIComponent(entry_id);
    return (await (
      await this.request('/api/v1/spaces/' + this.space + '/record' + query)
    ).json()) as RecordStepResponse;
  }
  async provenance(): Promise<ProvenanceResponse> {
    if (!this.space) throw new HostError('E_UNAVAILABLE');
    return (await (
      await this.request('/api/v1/spaces/' + this.space + '/provenance?limit=1000')
    ).json()) as ProvenanceResponse;
  }
  async sessions(): Promise<SessionHeader[]> {
    const page = await this.rpc<{ items?: SessionHeader[] }>('sessions.list', {});
    return Array.isArray(page?.items) ? page.items : [];
  }
  async newSession() {
    const result = await this.rpc<{ cancelled?: boolean }>('new_session', {});
    if (result?.cancelled) throw new HostError('E_CONFLICT');
  }
  async switchSession(sessionPath: string) {
    const result = await this.rpc<{ cancelled?: boolean }>('switch_session', { sessionPath });
    if (result?.cancelled) throw new HostError('E_CONFLICT');
  }
  async fork(entryId: string) {
    const result = await this.rpc<{ text?: string | null; cancelled?: boolean }>('fork', { entryId });
    if (result?.cancelled) throw new HostError('E_CONFLICT');
    return result ?? {};
  }
  setSessionName(name: string) {
    return this.rpc('set_session_name', { name });
  }
  async sessionStats(): Promise<SessionStats | undefined> {
    try {
      return await this.rpc<SessionStats>('get_session_stats', {});
    } catch {
      return undefined;
    }
  }
  compact(view: Snapshot, instructions?: string) {
    return this.rpc<{ summary?: string; tokens_before?: number; estimated_tokens_after?: number }>(
      'session.compact',
      {
        session_id: view.session_id,
        expected_focus_epoch: view.focus.focus_epoch ?? 0,
        idempotency_key: randomUUID(),
        ...(instructions ? { custom_instructions: instructions } : {}),
      },
    );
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
      await this.request(
        '/api/v1/models/active',
        { provider, model_id, thinking_level, apply_to: 'unconfigured' },
        false,
        'PUT',
      )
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
  prompt(view: Snapshot, text: string, attachments: PromptAttachment[] = []) {
    if (!this.ready || view.incomplete || view.active_turn || view.focus.resolution !== 'none')
      throw new HostError('E_CONFLICT');
    return this.rpc<{ turn_id: string; accepted_seq: number }>('session.prompt', {
      session_id: view.session_id,
      text,
      attachments,
      expected_focus_epoch: view.focus.focus_epoch ?? 0,
      idempotency_key: randomUUID(),
    });
  }
  steer(
    sessionId: string,
    text: string,
    expectedTurnId: string,
    expectedScope: object,
    anchors: unknown[] = [],
  ) {
    if (!this.ready) throw new HostError('E_UNAVAILABLE');
    return this.rpc<{ accepted: boolean; queued: boolean; anchors?: unknown[] }>('steer', {
      session_id: sessionId,
      text,
      expected_turn_id: expectedTurnId,
      expected_scope: expectedScope,
      anchors,
    });
  }
  recover(view: Snapshot, action: 'continue' | 'discard' | 'restart', interruption: Interruption) {
    if (!this.ready || !interruption.last_message) throw new HostError('E_CONFLICT');
    return this.rpc<RecoverResult>('session.recover', {
      session_id: view.session_id,
      action,
      expected_focus_epoch: view.focus.focus_epoch ?? 0,
      expected_last_message: interruption.last_message,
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
  /** 切换会话后重新订阅，让事件流跟上新的 session_id。 */
  resync(accepts: (session: string) => boolean): Promise<boolean> {
    const previous = this.resyncController;
    if (!this.ready || !previous || this.pendingResync) return Promise.resolve(false);
    this.syncEpoch++;
    this.synced = false;
    return new Promise((resolve) => {
      // Include the time waiting for subscription headers in the switch deadline.
      const timer = setTimeout(() => {
        finish(false);
        this.resyncController?.abort();
      }, 45000);
      const finish = (ok: boolean) => {
        if (this.pendingResync?.finish !== finish) return;
        clearTimeout(timer);
        this.pendingResync = undefined;
        resolve(ok);
      };
      this.pendingResync = { accepts, finish };
      previous.abort();
    });
  }

  async watch(
    cursor: Cursor | undefined,
    connected: (view: Snapshot) => Promise<void>,
    frame: (event: Frame, cursor: Cursor) => void,
    lost: () => void,
    health: (checking: boolean, lastSync: number) => void,
  ) {
    const { signal } = this.lifetime;
    let delay = 250;
    while (!signal.aborted) {
      this.syncEpoch++;
      const pending = this.pendingResync;
      const resync = new AbortController();
      this.resyncController = resync;
      const streamSignal = AbortSignal.any([signal, resync.signal]);
      let healthRecovery = false;
      try {
        this.link = validatedEndpoint(await this.supervisor.endpoint());
        const hello = await this.rpc<{ protocol: number; effective_limits?: { heartbeat_ms: number } }>(
          'hello',
          {
            protocol: { min: 1, max: 1 },
            protocol_schema: { min: 3, max: 3 },
            client: { purpose: 'daemon-rpc' },
          },
        );
        if (hello.protocol !== 1) throw new HostError('E_UNAVAILABLE');
        const spaces = (await (await this.request('/api/v1/spaces')).json()) as {
          space_id: string;
          root_path: string;
        }[];
        const project = spaces.find((s) => sameRoot(s.root_path, this.root));
        if (!project) throw new HostError('E_NOT_FOUND');
        this.space = encodeURIComponent(project.space_id);
        const view = await this.snapshot();
        if (pending && !pending.accepts(view.session_id)) throw new HostError('E_CONFLICT');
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
          'POST',
          streamSignal,
        );
        if (!response.body) throw new HostError('E_UNAVAILABLE');
        const reader = response.body.getReader();
        const advertised = hello.effective_limits?.heartbeat_ms;
        const heartbeat =
          typeof advertised === 'number' && Number.isFinite(advertised) && advertised > 0
            ? advertised
            : 15000;
        let lastSync = Date.now();
        let streamWatermark = view.watermark_seq;
        let checking = false;
        let checkGeneration = 0;
        let seenActivity = false;
        let seenUpdate = false;
        let checkWatermark = streamWatermark;
        let checkedView: Snapshot | undefined;
        let timer: ReturnType<typeof setTimeout> | undefined;
        let closed = false;
        const finishCheck = () => {
          if (!checking || !seenActivity || !checkedView) return;
          if (checkedView.session_id !== view.session_id || checkedView.watermark_seq > streamWatermark)
            return;
          // Updates observed while the panel was paused need a fresh Project
          // snapshot. Reuse the existing single reconnect path to install it.
          if (seenUpdate || checkedView.watermark_seq > checkWatermark) {
            healthRecovery = true;
            resync.abort();
            return;
          }
          checking = false;
          this.synced = true;
          health(false, lastSync);
          if (timer) clearTimeout(timer);
          timer = setTimeout(check, heartbeat * 3);
        };
        const activity = (update = false) => {
          lastSync = Date.now();
          this.initializing = false;
          if (checking) {
            seenActivity = true;
            seenUpdate ||= update;
            finishCheck();
            return;
          }
          health(false, lastSync);
          if (timer) clearTimeout(timer);
          timer = setTimeout(check, heartbeat * 3);
        };
        const check = () => {
          if (closed || streamSignal.aborted) return;
          checking = true;
          this.syncEpoch++;
          seenActivity = false;
          seenUpdate = false;
          checkWatermark = streamWatermark;
          checkedView = undefined;
          const generation = ++checkGeneration;
          this.synced = false;
          health(true, lastSync);
          // A successful HTTP snapshot alone does not establish stream health.
          // Wait for stream activity and compare its cursor to the snapshot.
          void this.snapshot()
            .then((current) => {
              if (!closed && !streamSignal.aborted && checking && generation === checkGeneration) {
                checkedView = current;
                finishCheck();
              }
            })
            .catch(() => {});
          timer = setTimeout(() => {
            if (checking) {
              healthRecovery = true;
              resync.abort();
            }
          }, heartbeat);
        };
        try {
          if (streamSignal.aborted) throw new HostError('E_UNAVAILABLE');
          this.synced = true;
          this.initializing = true;
          let initialTimer: ReturnType<typeof setTimeout> | undefined;
          let onAbort: (() => void) | undefined;
          try {
            await Promise.race([
              connected(view),
              new Promise<never>((_, reject) => {
                onAbort = () => reject(new HostError('E_UNAVAILABLE'));
                streamSignal.addEventListener('abort', onAbort, { once: true });
                initialTimer = setTimeout(() => {
                  healthRecovery = true;
                  this.syncEpoch++;
                  this.synced = false;
                  resync.abort();
                }, heartbeat * 3);
                if (streamSignal.aborted) onAbort();
              }),
            ]);
          } finally {
            if (initialTimer) clearTimeout(initialTimer);
            if (onAbort) streamSignal.removeEventListener('abort', onAbort);
          }
          if (streamSignal.aborted) throw new HostError('E_UNAVAILABLE');
          // A successful subscription response is not stream activity. Wait
          // for a valid frame before exposing the snapshot as live.
          timer = setTimeout(() => {
            healthRecovery = true;
            this.syncEpoch++;
            this.synced = false;
            resync.abort();
          }, heartbeat * 3);
          delay = 250;
          const decoder = new TextDecoder();
          let carry = '';
          for (;;) {
            const part = await reader.read();
            if (part.done || streamSignal.aborted) break;
            carry += decoder.decode(part.value, { stream: true });
            const lines = carry.split('\n');
            carry = lines.pop()!;
            if (carry.length > 8_388_608) throw new HostError('E_UNAVAILABLE');
            for (const line of lines) {
              if (streamSignal.aborted) break;
              if (!line.startsWith('data: ')) continue;
              const raw = line.slice(6);
              const event = JSON.parse(raw) as Frame & {
                error?: unknown;
                kind?: string;
                watermark?: number;
              };
              if (event.error) throw new HostError('E_CONFLICT');
              if (event.kind !== 'event') continue;
              state.receive(raw + '\n', Date.now());
              if (typeof event.watermark === 'number')
                streamWatermark = Math.max(streamWatermark, event.watermark);
              const watermark = JSON.parse(state.snapshot()) as Snapshot;
              if (!checking && event.type !== 'server.heartbeat' && event.seq > view.watermark_seq) {
                cursor = { session: view.session_id, seq: watermark.watermark_seq };
                frame(event, cursor);
              }
              if (streamSignal.aborted) break;
              activity(event.type !== 'server.heartbeat');
              if (this.ready) pending?.finish(true);
            }
          }
        } finally {
          this.synced = false;
          this.initializing = false;
          closed = true;
          if (timer) clearTimeout(timer);
          await reader.cancel().catch(() => {});
        }
      } catch {
        // Reconnect with a full snapshot on gaps, a changed endpoint, a
        // malformed stream, or a stale cursor. Never retry a mutation.
        cursor = undefined;
      } finally {
        pending?.finish(false);
        if (this.resyncController === resync) this.resyncController = undefined;
      }
      if (resync.signal.aborted && !signal.aborted && !healthRecovery) {
        // 主动切换会话时立即重订阅，直到目标流的首帧到达才重新就绪。
        cursor = undefined;
        delay = 250;
        continue;
      }
      this.synced = false;
      this.syncEpoch++;
      this.link = undefined;
      if (signal.aborted) break;
      lost();
      await new Promise((resolve) => setTimeout(resolve, delay));
      delay = Math.min(delay * 2, 5000);
    }
  }

  async restart() {
    if (this.pendingResync) {
      this.pendingResync.finish(false);
      this.resyncController?.abort();
    }
    this.syncEpoch++;
    this.synced = false;
    await this.supervisor.stop();
    if (!this.lifetime.signal.aborted) await this.start();
  }

  async stop() {
    this.pendingResync?.finish(false);
    this.syncEpoch++;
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
