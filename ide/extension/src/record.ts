// 执行记录：把 /record 返回的原始条目整理成能看懂的步骤，并把回复里可核对的说法和记录对一遍。
// 纯函数，不依赖 vscode 或 host，测试直接 import 编译后的 extension/out/record.js。

export type RecordEntry = {
  entry_id: string;
  timestamp_ms: number;
  kind: string;
  payload: Record<string, unknown>;
};

export type RecordResponse = {
  session_id: string;
  generated_at_ms: number;
  step_count: number;
  skipped_lines: number;
  entries: RecordEntry[];
};

export type RecordStepResponse = {
  session_id: string;
  entry_id: string;
  content: string;
  content_total_bytes: number;
  content_total_lines: number;
  content_truncated: boolean;
};

export type StepCategory =
  | 'read'
  | 'write'
  | 'delete'
  | 'rename'
  | 'command'
  | 'network'
  | 'app'
  | 'approval'
  | 'subagent'
  | 'model'
  | 'other';

export type StepStatus = 'ok' | 'failed' | 'denied' | 'pending';

export type RecordStepOutput = {
  text: string;
  totalLines: number;
  truncated: boolean;
};

export type RecordStep = {
  index: number;
  entryId: string;
  callId: string;
  timestampMs: number;
  category: StepCategory;
  tool: string;
  title: string;
  target: string;
  status: StepStatus;
  key: boolean;
  durationMs: number | undefined;
  input: unknown;
  output: RecordStepOutput;
  error: string;
  arguments: Record<string, unknown>;
  raw: RecordEntry;
};

export type ProvenanceHunk = {
  old_start: number;
  old_lines: number;
  new_start: number;
  new_lines: number;
  summary?: string | undefined;
};

export type ProvenanceRecord = {
  event_id?: string | undefined;
  timestamp_ms?: number | undefined;
  path: string;
  old_path?: string | undefined;
  kind: string;
  source?: string | undefined;
  session_id?: string | undefined;
  space_id?: string | undefined;
  tool_name?: string | undefined;
  tool_call_id?: string | undefined;
  before_sha256?: string | undefined;
  after_sha256?: string | undefined;
  hunks?: ProvenanceHunk[] | undefined;
  reason_summary?: string | undefined;
};

export type ProvenanceEntry = {
  path: string;
  line_start?: number | undefined;
  line_end?: number | undefined;
  status?: string | undefined;
  relation_source?: string | undefined;
  attribution_source?: string | undefined;
  record?: ProvenanceRecord | undefined;
  matched_hunks?: ProvenanceHunk[] | undefined;
  stale?: boolean | undefined;
  reason?: string | undefined;
};

export type ProvenanceResponse = {
  space_id?: string | undefined;
  path?: string | null;
  workspace_revision?: number | undefined;
  entries?: ProvenanceEntry[] | undefined;
};

export type FileChange = {
  path: string;
  action: 'created' | 'modified' | 'deleted' | 'renamed';
  stepIndex: number;
  tool: string;
  status: StepStatus;
  detail: string;
  from?: string | undefined;
  before?: string | undefined;
  after?: string | undefined;
  hunks?: ProvenanceHunk[] | undefined;
  source?: string | undefined;
  attribution?: string | undefined;
  relationSource?: string | undefined;
  workspaceRevision?: number | undefined;
  stale?: boolean | undefined;
  reason?: string | undefined;
};

export type ClaimVerdict = 'mismatch' | 'match' | 'unverified';

export type ClaimCheck = {
  kind: string;
  claim: string;
  verdict: ClaimVerdict;
  record: string;
  summary: string;
};

export type RecordView = {
  loaded: boolean;
  loading: boolean;
  error: string;
  generatedAtMs: number;
  stepCount: number;
  skippedLines: number;
  steps: RecordStep[];
  keySteps: RecordStep[];
  fileChanges: FileChange[];
  claimChecks: ClaimCheck[];
};

export function emptyRecord(): RecordView {
  return {
    loaded: false,
    loading: false,
    error: '',
    generatedAtMs: 0,
    stepCount: 0,
    skippedLines: 0,
    steps: [],
    keySteps: [],
    fileChanges: [],
    claimChecks: [],
  };
}

const asObject = (value: unknown): Record<string, unknown> =>
  value !== null && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};

const asText = (value: unknown): string => (typeof value === 'string' ? value : '');

const asNumber = (value: unknown): number | undefined =>
  typeof value === 'number' && Number.isFinite(value) ? value : undefined;

export function contentText(value: unknown): string {
  if (typeof value === 'string') return value;
  if (Array.isArray(value)) {
    return value.map((block) => asText(asObject(block).text)).join('');
  }
  return '';
}

function countLines(value: string): number {
  if (value === '') return 0;
  return value.replace(/\n$/, '').split('\n').length;
}

function firstLine(value: string): string {
  const line = value.trim().split('\n')[0] || '';
  return line.length > 160 ? line.slice(0, 160) + '…' : line;
}

function makeOutput(text: string, totalLines?: number, truncated?: boolean): RecordStepOutput {
  return { text, totalLines: totalLines ?? countLines(text), truncated: truncated === true };
}

const READ_TOOLS = new Set(['read', 'ls', 'grep', 'find', 'glob', 'lsp', 'search', 'tool_search']);
const WRITE_TOOLS = new Set([
  'write',
  'edit',
  'multi_edit',
  'apply_patch',
  'notebook_edit',
  'ast_truncate',
]);
const COMMAND_TOOLS = new Set(['bash', 'powershell', 'shell', 'terminal']);
const NETWORK_TOOLS = new Set(['web_fetch', 'web_search', 'fetch', 'http_request']);
const SUBAGENT_TOOLS = new Set([
  'task',
  'task_send',
  'task_wait',
  'task_interrupt',
  'task_resume',
  'subagent',
]);
const APP_TOOLS = new Set(['background_task', 'cancel_background_task']);

function commandOf(step: RecordStep): string {
  return asText(step.arguments.command) || asText(step.arguments.cmd);
}

function commandCategory(command: string): StepCategory | undefined {
  if (/(?:^|[;&|]\s*)(?:sudo\s+)?(?:rm|rmdir|unlink)\b/.test(command)) return 'delete';
  if (/(?:^|[;&|]\s*)git\s+rm\b/.test(command)) return 'delete';
  if (/(?:^|[;&|]\s*)(?:sudo\s+)?(?:mv|move)\b/.test(command)) return 'rename';
  if (/(?:^|[;&|]\s*)git\s+mv\b/.test(command)) return 'rename';
  if (/\b(?:curl|wget|ssh|scp|rsync|nc|netcat)\b/.test(command)) return 'network';
  return undefined;
}

function argPath(args: Record<string, unknown>): string {
  for (const key of ['path', 'file_path', 'filePath', 'file', 'filename', 'target', 'notebook_path']) {
    const value = args[key];
    if (typeof value === 'string' && value) return value;
  }
  return '';
}

function classify(tool: string, args: Record<string, unknown>): StepCategory {
  const name = tool.toLowerCase();
  if (READ_TOOLS.has(name)) return 'read';
  if (WRITE_TOOLS.has(name)) return 'write';
  if (COMMAND_TOOLS.has(name)) {
    if (args.background === true) return 'app';
    return commandCategory(asText(args.command) || asText(args.cmd)) ?? 'command';
  }
  if (NETWORK_TOOLS.has(name)) return 'network';
  if (SUBAGENT_TOOLS.has(name)) return 'subagent';
  if (APP_TOOLS.has(name)) return 'app';
  return 'other';
}

function stepTitle(category: StepCategory, tool: string, target: string): string {
  switch (category) {
    case 'read':
      return target ? `读取 ${target}` : '读取';
    case 'write':
      return target ? `${tool === 'write' ? '写入' : '修改'} ${target}` : '修改文件';
    case 'delete':
      return target ? `删除 ${target}` : '删除文件';
    case 'rename':
      return target ? `重命名 ${target}` : '重命名文件';
    case 'command':
      return '运行命令';
    case 'network':
      return target ? `访问网络 ${target}` : '访问网络';
    case 'app':
      return tool === 'background_task' || tool === 'cancel_background_task'
        ? '后台任务'
        : target
          ? `后台程序 ${target}`
          : '后台程序';
    case 'approval':
      return '审批';
    case 'subagent':
      return target ? `子代理 ${target}` : '子代理';
    case 'model':
      return '模型';
    default:
      return tool || '其他';
  }
}

function toolTarget(args: Record<string, unknown>): string {
  const path = argPath(args);
  if (path) return path;
  const command = asText(args.command) || asText(args.cmd);
  if (command) return firstLine(command);
  const url = asText(args.url);
  if (url) return url;
  const description = asText(args.description) || asText(args.prompt);
  if (description) return firstLine(description);
  return '';
}

type ToolResultInfo = { entry: RecordEntry; message: Record<string, unknown> };

function deniedByText(text: string): boolean {
  return /(?:permission denied|\bdenied\b|\bdeny\b|拒绝|被拒|不允许)/i.test(text);
}

function isKeyStep(step: RecordStep): boolean {
  if (step.tool === 'compaction') return true;
  switch (step.category) {
    case 'write':
    case 'delete':
    case 'rename':
    case 'network':
    case 'app':
    case 'approval':
    case 'subagent':
      return true;
    case 'command':
      return step.status !== 'ok' || commandHasAction(commandOf(step));
    case 'model':
      return step.tool !== 'model';
    case 'read':
    case 'other':
      return step.status === 'failed' || step.status === 'denied';
    default:
      return step.status === 'failed' || step.status === 'denied';
  }
}

const ACTIONABLE_COMMAND = [
  /(?:^|[;&|(]\s*)(?:sudo\s+)?(?:rm|rmdir|unlink|mv|cp|install|touch|mkdir|tee|dd|patch|chmod|chown|truncate|ln)\b/,
  /\bgit\s+(?:rm|mv|commit|push|add|apply|reset|checkout|switch|rebase|merge|clean)\b/,
  /(?:^|[\s;&|])>>?\s*\S/,
  /\bsed\s+-i\b/,
];

function commandHasAction(command: string): boolean {
  if (commandCategory(command) !== undefined) return true;
  if (isTestCommand(command)) return true;
  return ACTIONABLE_COMMAND.some((pattern) => pattern.test(command));
}

export function buildRecord(entries: RecordEntry[], provenance?: ProvenanceResponse | null): RecordStep[] {
  // provenance 的合并放在 fileChanges 里，这里只保留参数以对齐契约签名。
  void provenance;

  const results = new Map<string, ToolResultInfo>();
  for (const entry of entries) {
    if (entry.kind !== 'message') continue;
    const message = asObject(entry.payload.message);
    if (asText(message.role) !== 'toolResult') continue;
    const callId = asText(message.toolCallId);
    if (callId) results.set(callId, { entry, message });
  }

  const steps: RecordStep[] = [];
  const consumed = new Set<string>();
  const approvals = new Map<string, RecordStep>();
  const deniedCalls = new Map<string, string>();
  const push = (step: RecordStep) => {
    step.index = steps.length;
    steps.push(step);
    return step;
  };

  for (const entry of entries) {
    if (entry.kind === 'message') {
      const message = asObject(entry.payload.message);
      const role = asText(message.role);
      if (role === 'assistant') {
        const blocks = Array.isArray(message.content) ? message.content : [];
        const texts: string[] = [];
        for (const raw of blocks) {
          const block = asObject(raw);
          if (block.type === 'text') texts.push(asText(block.text));
        }
        const content = texts.join('\n').trim();
        if (content) {
          push({
            index: 0,
            entryId: entry.entry_id,
            callId: '',
            timestampMs: entry.timestamp_ms,
            category: 'model',
            tool: 'model',
            title: '模型回复',
            target: firstLine(content),
            status: 'ok',
            key: false,
            durationMs: asNumber(message.durationMs),
            input: undefined,
            output: makeOutput(content),
            error: '',
            arguments: {},
            raw: entry,
          });
        }
        for (const raw of blocks) {
          const block = asObject(raw);
          if (block.type !== 'toolCall') continue;
          const callId = asText(block.id);
          const tool = asText(block.name) || 'tool';
          const args = asObject(block.arguments);
          const result = callId ? results.get(callId) : undefined;
          if (callId && result) consumed.add(callId);
          const category = classify(tool, args);
          const target = toolTarget(args);
          const isError = result ? result.message.isError === true : false;
          const resultText = result ? contentText(result.message.content) : '';
          const outputLines = result
            ? (asNumber(result.entry.payload.content_total_lines) ?? countLines(resultText))
            : 0;
          const outputTruncated = result ? result.entry.payload.content_truncated === true : false;
          const status: StepStatus = result
            ? isError
              ? deniedByText(resultText)
                ? 'denied'
                : 'failed'
              : 'ok'
            : 'pending';
          push({
            index: 0,
            entryId: result ? result.entry.entry_id : entry.entry_id,
            callId,
            timestampMs: entry.timestamp_ms,
            category,
            tool,
            title: stepTitle(category, tool, target),
            target,
            status,
            key: false,
            durationMs: result ? asNumber(result.message.durationMs) : undefined,
            input: Object.keys(args).length ? args : undefined,
            output: makeOutput(resultText, outputLines, outputTruncated),
            error: status === 'failed' || status === 'denied' ? firstLine(resultText) : '',
            arguments: args,
            raw: result ? result.entry : entry,
          });
        }
        continue;
      }
      if (role === 'toolResult') {
        const callId = asText(message.toolCallId);
        if (callId && consumed.has(callId)) continue;
        const tool = asText(message.toolName) || 'tool';
        const category = classify(tool, {});
        const resultText = contentText(message.content);
        const isError = message.isError === true;
        push({
          index: 0,
          entryId: entry.entry_id,
          callId,
          timestampMs: entry.timestamp_ms,
          category,
          tool,
          title: stepTitle(category, tool, ''),
          target: '',
          status: isError ? (deniedByText(resultText) ? 'denied' : 'failed') : 'ok',
          key: false,
          durationMs: asNumber(message.durationMs),
          input: undefined,
          output: makeOutput(
            resultText,
            asNumber(entry.payload.content_total_lines) ?? countLines(resultText),
            entry.payload.content_truncated === true,
          ),
          error: isError ? firstLine(resultText) : '',
          arguments: {},
          raw: entry,
        });
        continue;
      }
      continue;
    }

    if (entry.kind === 'approval_request') {
      const payload = entry.payload;
      const approvalId = asText(payload.approvalId);
      const tool = asText(payload.tool);
      const prompt = asText(payload.prompt);
      const reason = asText(payload.reason);
      const step = push({
        index: 0,
        entryId: entry.entry_id,
        callId: asText(payload.toolCallId),
        timestampMs: entry.timestamp_ms,
        category: 'approval',
        tool: 'approval',
        title: `审批：${tool || '工具'}`,
        target: prompt || tool,
        status: 'pending',
        key: true,
        durationMs: undefined,
        input: {
          tool,
          prompt,
          reason,
          resourceScope: payload.resourceScope,
          permissionMode: payload.permissionMode,
          argsDigest: payload.argsDigest,
        },
        output: makeOutput(''),
        error: '',
        arguments: { ...payload },
        raw: entry,
      });
      if (approvalId) approvals.set(approvalId, step);
      continue;
    }

    if (entry.kind === 'approval_decision') {
      const payload = entry.payload;
      const approvalId = asText(payload.approvalId);
      const decision = asText(payload.decision);
      const target = approvals.get(approvalId);
      const approved = decision === 'approved' || decision === 'approved_always';
      if (target) {
        target.status = approved ? 'ok' : 'denied';
        target.error = asText(payload.reason);
        target.output = makeOutput(`决定：${decision}（${asText(payload.decidedBy) || 'unknown'}）`, 1);
        if (!approved && target.callId) deniedCalls.set(target.callId, asText(payload.reason));
      } else {
        push({
          index: 0,
          entryId: entry.entry_id,
          callId: '',
          timestampMs: entry.timestamp_ms,
          category: 'approval',
          tool: 'approval',
          title: `审批决定：${decision}`,
          target: approvalId,
          status: approved ? 'ok' : 'denied',
          key: true,
          durationMs: undefined,
          input: payload,
          output: makeOutput(''),
          error: asText(payload.reason),
          arguments: { ...payload },
          raw: entry,
        });
      }
      continue;
    }

    if (entry.kind === 'approval_execution') {
      const payload = entry.payload;
      const approvalId = asText(payload.approval_id);
      const target = approvals.get(approvalId);
      const phase = asText(payload.phase);
      if (target) {
        if (phase === 'result' && target.status === 'pending') target.status = 'ok';
        if (phase === 'outcome_unknown') {
          target.status = 'failed';
          target.error = target.error || '执行结果未知';
        }
      } else {
        push({
          index: 0,
          entryId: entry.entry_id,
          callId: '',
          timestampMs: entry.timestamp_ms,
          category: 'approval',
          tool: 'approval_execution',
          title: `审批执行：${phase || '未知'}`,
          target: approvalId,
          status: phase === 'outcome_unknown' ? 'failed' : phase === 'result' ? 'ok' : 'pending',
          key: true,
          durationMs: undefined,
          input: payload,
          output: makeOutput(''),
          error: phase === 'outcome_unknown' ? '执行结果未知' : '没有对应的审批请求',
          arguments: { ...payload },
          raw: entry,
        });
      }
      continue;
    }

    if (entry.kind === 'background_task') {
      const payload = entry.payload;
      const details = asObject(payload.details);
      const taskId = asText(details.taskId);
      const status = asText(details.status);
      const content = asText(payload.content);
      const failed =
        status === 'failed' ||
        status === 'error' ||
        status === 'timed_out' ||
        status === 'interrupted' ||
        status === 'cancelled';
      const pending = status === 'queued' || status === 'running';
      const stepStatus: StepStatus = failed ? 'failed' : pending ? 'pending' : 'ok';
      const stepError = failed
        ? asText(details.reason) || (status === 'cancelled' ? '已取消' : status)
        : '';
      push({
        index: 0,
        entryId: entry.entry_id,
        callId: '',
        timestampMs: entry.timestamp_ms,
        category: 'app',
        tool: 'background_task',
        title: `后台程序 ${taskId || ''}`.trim(),
        target: taskId || asText(details.summary) || '',
        status: stepStatus,
        key: true,
        durationMs: undefined,
        input: details,
        output: makeOutput(content),
        error: stepError,
        arguments: { ...details },
        raw: entry,
      });
      continue;
    }

    if (entry.kind === 'model_change') {
      const data = asObject(asObject(entry.payload.data).data ?? entry.payload.data);
      const modelId = asText(data.modelId) || asText(data.model_id);
      const provider = asText(data.provider);
      push({
        index: 0,
        entryId: entry.entry_id,
        callId: '',
        timestampMs: entry.timestamp_ms,
        category: 'model',
        tool: 'model_change',
        title: `切换模型 ${modelId}`.trim(),
        target: modelId,
        status: 'ok',
        key: true,
        durationMs: undefined,
        input: { provider, modelId },
        output: makeOutput(''),
        error: '',
        arguments: { provider, modelId },
        raw: entry,
      });
      continue;
    }

    if (entry.kind === 'compaction') {
      push({
        index: 0,
        entryId: entry.entry_id,
        callId: '',
        timestampMs: entry.timestamp_ms,
        category: 'other',
        tool: 'compaction',
        title: '压缩上下文',
        target: '',
        status: 'ok',
        key: true,
        durationMs: undefined,
        input: undefined,
        output: makeOutput(''),
        error: '',
        arguments: {},
        raw: entry,
      });
      continue;
    }

    if (entry.kind === 'usage') continue;

    if (entry.kind === 'other') {
      const payload = entry.payload;
      const data = asObject(payload.data);
      const rawType = asText(data.type);
      const type =
        asText(payload.custom_type) ||
        (rawType && rawType !== 'custom' && rawType !== 'custom_message' ? rawType : '') ||
        'other';
      if (type === 'thinking_level_change') continue;
      push({
        index: 0,
        entryId: entry.entry_id,
        callId: '',
        timestampMs: entry.timestamp_ms,
        category: 'other',
        tool: type,
        title: type,
        target: '',
        status: 'ok',
        key: false,
        durationMs: undefined,
        input: Object.keys(payload).length ? payload : undefined,
        output: makeOutput(''),
        error: '',
        arguments: {},
        raw: entry,
      });
    }
  }

  for (const step of steps) {
    if (step.category !== 'approval' && step.callId && deniedCalls.has(step.callId)) {
      const reason = deniedCalls.get(step.callId) || '';
      step.status = 'denied';
      step.error =
        step.error && reason && step.error !== reason ? `${step.error}（${reason}）` : step.error || reason;
    }
  }
  for (const step of steps) step.key = isKeyStep(step);
  return steps;
}

export function keySteps(steps: RecordStep[]): RecordStep[] {
  return steps.filter((step) => step.key);
}

function shellTokens(value: string): string[] {
  const tokens: string[] = [];
  let current = '';
  let quote = '';
  for (const ch of value) {
    if (quote) {
      if (ch === quote) quote = '';
      else current += ch;
    } else if (ch === "'" || ch === '"') {
      quote = ch;
    } else if (/\s/.test(ch)) {
      if (current) {
        tokens.push(current);
        current = '';
      }
    } else {
      current += ch;
    }
  }
  if (current) tokens.push(current);
  return tokens;
}

function shellSegments(command: string): string[] {
  const out: string[] = [];
  let quote = '';
  let start = 0;
  for (let i = 0; i < command.length; i++) {
    const ch = command[i];
    if (quote) {
      if (ch === '\\' && quote === '"') i++;
      else if (ch === quote) quote = '';
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
      continue;
    }
    if (ch === ';' || ch === '|') {
      out.push(command.slice(start, i));
      if (ch === '|' && command[i + 1] === '|') i++;
      start = i + 1;
    } else if (ch === '&' && command[i + 1] === '&') {
      out.push(command.slice(start, i));
      i++;
      start = i + 1;
    }
  }
  out.push(command.slice(start));
  return out;
}

function deleteTargets(command: string): string[] {
  const out: string[] = [];
  for (const part of command.split(/&&|\|\||[;|]/)) {
    const match = part.trim().match(/^(?:sudo\s+)?(?:rm|rmdir|unlink|git\s+rm)\s+(.+)$/);
    if (!match) continue;
    for (const token of shellTokens(match[1])) {
      if (!token || token.startsWith('-')) continue;
      out.push(token);
    }
  }
  return out;
}

type RenamePair = { from: string; to: string };

function redirectTargets(text: string): string[] {
  const out: string[] = [];
  let quote = '';
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if (quote) {
      if (ch === quote) quote = '';
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      continue;
    }
    if (ch !== '>') continue;
    let j = i + 1;
    if (text[j] === '>') j++;
    while (j < text.length && (text[j] === ' ' || text[j] === '\t')) j++;
    if (text[j] === '&' || text[j] === '=') {
      i = j;
      continue;
    }
    let target = '';
    if (text[j] === '"' || text[j] === "'") {
      const mark = text[j];
      j++;
      while (j < text.length && text[j] !== mark) {
        target += text[j];
        j++;
      }
      j++;
    } else {
      while (j < text.length && !/[\s;&|]/.test(text[j])) {
        target += text[j];
        j++;
      }
    }
    if (target) out.push(target);
    i = j - 1;
  }
  return out;
}

function awkStatements(body: string): string[] {
  const out: string[] = [];
  let quote = '';
  let depth = 0;
  let start = 0;
  for (let i = 0; i < body.length; i++) {
    const ch = body[i];
    if (quote) {
      if (ch === '\\') i++;
      else if (ch === quote) quote = '';
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
      continue;
    }
    if (ch === '(' || ch === '{' || ch === '[') depth++;
    else if (ch === ')' || ch === '}' || ch === ']') depth = Math.max(0, depth - 1);
    else if ((ch === ';' || ch === '\n') && depth === 0) {
      out.push(body.slice(start, i));
      start = i + 1;
    }
  }
  out.push(body.slice(start));
  return out;
}

function awkPrintStatements(statement: string): string[] {
  const out: string[] = [];
  let quote = '';
  for (let i = 0; i < statement.length; i++) {
    const ch = statement[i];
    if (quote) {
      if (ch === '\\') i++;
      else if (ch === quote) quote = '';
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
      continue;
    }
    if (!/[A-Za-z_]/.test(ch)) continue;
    let j = i;
    while (j < statement.length && /[A-Za-z0-9_]/.test(statement[j])) j++;
    const word = statement.slice(i, j);
    if (word === 'print' || word === 'printf') out.push(statement.slice(i));
    i = j - 1;
  }
  return out;
}

function awkRedirectTargets(statement: string): string[] {
  const out: string[] = [];
  let quote = '';
  let depth = 0;
  for (let i = 0; i < statement.length; i++) {
    const ch = statement[i];
    if (quote) {
      if (ch === quote) quote = '';
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
      continue;
    }
    if (ch === '(') {
      depth++;
      continue;
    }
    if (ch === ')') {
      depth = Math.max(0, depth - 1);
      continue;
    }
    if (ch !== '>' || depth > 0) continue;
    let j = i + 1;
    if (statement[j] === '>') j++;
    if (statement[j] === '=') continue;
    while (j < statement.length && (statement[j] === ' ' || statement[j] === '\t')) j++;
    let target = '';
    let quoted = false;
    if (statement[j] === '"' || statement[j] === "'") {
      quoted = true;
      const mark = statement[j];
      j++;
      while (j < statement.length && statement[j] !== mark) {
        target += statement[j];
        j++;
      }
      j++;
    } else {
      while (j < statement.length && /[A-Za-z0-9_./-]/.test(statement[j])) {
        target += statement[j];
        j++;
      }
    }
    if (target && (quoted || /^[A-Za-z_./][A-Za-z0-9_./-]*$/.test(target))) out.push(target);
    i = j - 1;
  }
  return out;
}

function shellWriteTargets(command: string): string[] {
  const out: string[] = [];
  const push = (token: string): void => {
    const clean = token.replace(/^['"]|['"]$/g, '');
    if (clean && !clean.startsWith('-') && !clean.startsWith('/dev/')) out.push(clean);
  };
  for (const part of shellSegments(command)) {
    const trimmed = part.trim();
    for (const target of redirectTargets(trimmed)) push(target);
    const rawTokens = shellTokens(trimmed);
    const tokens = rawTokens.filter((token) => !/^[A-Za-z_][A-Za-z0-9_]*=/.test(token));
    let i = 0;
    while (i < tokens.length && (tokens[i] === 'sudo' || tokens[i] === 'env' || tokens[i] === 'command'))
      i++;
    const head = tokens[i]?.replace(/^\.\//, '');
    if (!head) continue;
    const rest = tokens.slice(i + 1);
    if (head === 'cp' || head === 'install' || head === 'rsync') {
      const plain = rest.filter((token) => !token.startsWith('-'));
      if (plain.length >= 2) push(plain[plain.length - 1]);
      continue;
    }
    if (head === 'tee') {
      for (const token of rest) if (!token.startsWith('-')) push(token);
      continue;
    }
    if (head === 'sed') {
      const sedTokens: string[] = [];
      for (let j = 0; j < rest.length; j++) {
        const token = rest[j];
        if (/^\d?>>?/.test(token)) {
          if (/^\d?>>?$/.test(token)) j++;
          continue;
        }
        sedTokens.push(token);
      }
      let inPlace = false;
      let scriptGiven = false;
      let scriptFile = false;
      let endOptions = false;
      const plain: string[] = [];
      for (let j = 0; j < sedTokens.length; j++) {
        const token = sedTokens[j];
        if (endOptions) {
          plain.push(token);
          continue;
        }
        if (token === '--') {
          endOptions = true;
          continue;
        }
        if (token.startsWith('--')) {
          if (token === '--in-place' || token.startsWith('--in-place=')) inPlace = true;
          else if (token === '--expression') {
            scriptGiven = true;
            j++;
          } else if (token.startsWith('--expression=')) scriptGiven = true;
          else if (token === '--file') {
            scriptFile = true;
            j++;
          } else if (token.startsWith('--file=')) scriptFile = true;
          continue;
        }
        if (token.startsWith('-') && token.length > 1) {
          for (let k = 1; k < token.length; k++) {
            const ch = token[k];
            if (ch === 'i') {
              inPlace = true;
              break;
            }
            if (ch === 'e' || ch === 'f') {
              if (ch === 'e') scriptGiven = true;
              else scriptFile = true;
              if (k === token.length - 1) j++;
              break;
            }
          }
          continue;
        }
        plain.push(token);
      }
      if (!inPlace) continue;
      if (!scriptGiven && !scriptFile) plain.splice(0, 1);
      for (const token of plain) push(token);
      continue;
    }
    if (head === 'awk') {
      const quoted = [...trimmed.matchAll(/'([^']*)'|"((?:[^"\\]|\\.)*)"/g)].map(
        (match) => match[1] ?? match[2],
      );
      const programs = quoted.some((text) => text.includes('{')) ? quoted : rest;
      for (const program of programs) {
        for (const block of program.matchAll(/\{[^{}]*\}/g)) {
          for (const statement of awkStatements(block[0].slice(1, -1))) {
            for (const part of awkPrintStatements(statement)) {
              for (const target of awkRedirectTargets(part)) push(target);
            }
          }
        }
      }
      continue;
    }
    if (head === 'dd') {
      for (const token of rawTokens) if (token.startsWith('of=')) push(token.slice(3));
    }
  }
  return out;
}

function renameTargets(command: string): RenamePair[] {
  const out: RenamePair[] = [];
  for (const part of command.split(/&&|\|\||[;|]/)) {
    const match = part.trim().match(/^(?:sudo\s+)?(?:mv|move|git\s+mv)\s+(.+)$/);
    if (!match) continue;
    const tokens = shellTokens(match[1]).filter((token) => !token.startsWith('-'));
    if (tokens.length < 2) continue;
    const to = tokens[tokens.length - 1];
    for (const from of tokens.slice(0, -1)) out.push({ from, to });
  }
  return out;
}

type ProvenanceRecordEntry = { entry: ProvenanceEntry; record: ProvenanceRecord };

function provenanceEntries(
  provenance?: ProvenanceResponse | null,
  sessionId?: string,
): ProvenanceRecordEntry[] {
  const out: ProvenanceRecordEntry[] = [];
  if (!provenance || !Array.isArray(provenance.entries)) return out;
  for (const entry of provenance.entries) {
    if (!entry.record) continue;
    if (sessionId && entry.record.session_id && entry.record.session_id !== sessionId) continue;
    out.push({ entry, record: entry.record });
  }
  return out;
}

function actionFromKind(kind: string): FileChange['action'] {
  switch (kind) {
    case 'create':
      return 'created';
    case 'delete':
      return 'deleted';
    case 'rename':
      return 'renamed';
    default:
      return 'modified';
  }
}

function changeBounds(hunks: ProvenanceHunk[] | undefined): { before?: string; after?: string } {
  if (!hunks || hunks.length === 0) return {};
  return {
    before: hunks.map((hunk) => `改动前 第 ${hunk.old_start} 行起 ${hunk.old_lines} 行`).join('、'),
    after: hunks.map((hunk) => `改动后 第 ${hunk.new_start} 行起 ${hunk.new_lines} 行`).join('、'),
  };
}

function changeFromProvenance(
  item: ProvenanceRecordEntry,
  stepIndex: number,
  tool: string,
  status: StepStatus,
  detail: string,
  workspaceRevision?: number,
): FileChange {
  const { entry, record } = item;
  const hunks = record.hunks && record.hunks.length ? record.hunks : (entry.matched_hunks ?? []);
  const bounds = changeBounds(hunks);
  const action = actionFromKind(record.kind);
  const change: FileChange = { path: record.path, action, stepIndex, tool, status, detail };
  if (action === 'renamed' && record.old_path) change.from = record.old_path;
  if (bounds.before) change.before = bounds.before;
  if (bounds.after) change.after = bounds.after;
  if (hunks.length) change.hunks = hunks;
  if (record.source) change.source = record.source;
  if (entry.attribution_source) change.attribution = entry.attribution_source;
  if (entry.relation_source) change.relationSource = entry.relation_source;
  if (workspaceRevision !== undefined) change.workspaceRevision = workspaceRevision;
  if (entry.stale === true) change.stale = true;
  const reason = entry.reason ?? record.reason_summary;
  if (reason) change.reason = reason;
  return change;
}

export function fileChanges(
  steps: RecordStep[],
  provenance?: ProvenanceResponse | null,
  sessionId?: string,
): FileChange[] {
  const records = provenanceEntries(provenance, sessionId);
  const used = new Set<ProvenanceRecordEntry>();
  const revision = asNumber(provenance?.workspace_revision);
  const readPaths = new Set<string>();
  for (const step of steps) {
    if (step.category === 'read' && step.target) readPaths.add(step.target);
  }
  const seen = new Set<string>();
  const byCall = (callId: string): ProvenanceRecordEntry[] =>
    callId ? records.filter((item) => item.record.tool_call_id === callId && !used.has(item)) : [];

  const out: FileChange[] = [];
  const pushShellWrites = (step: RecordStep): void => {
    for (const target of shellWriteTargets(commandOf(step))) {
      out.push({
        path: target,
        action: 'modified',
        stepIndex: step.index,
        tool: step.tool,
        status: step.status,
        detail: step.error,
      });
    }
  };
  for (const step of steps) {
    if (step.category === 'write' && step.target) {
      const hits = byCall(step.callId);
      if (hits.length) {
        for (const hit of hits) {
          used.add(hit);
          out.push(
            changeFromProvenance(
              hit,
              step.index,
              step.tool,
              step.status,
              step.error || hit.record.reason_summary || '',
              revision,
            ),
          );
        }
        seen.add(step.target);
        continue;
      }
      const created = step.tool === 'write' && !seen.has(step.target) && !readPaths.has(step.target);
      seen.add(step.target);
      out.push({
        path: step.target,
        action: created ? 'created' : 'modified',
        stepIndex: step.index,
        tool: step.tool,
        status: step.status,
        detail: step.error,
      });
      continue;
    }
    if (step.category === 'delete') {
      pushShellWrites(step);
      for (const pair of renameTargets(commandOf(step))) {
        out.push({
          path: pair.to,
          action: 'modified',
          stepIndex: step.index,
          tool: step.tool,
          status: step.status,
          detail: step.error,
        });
      }
      const hits = byCall(step.callId);
      if (hits.length) {
        for (const hit of hits) {
          used.add(hit);
          out.push(
            changeFromProvenance(
              hit,
              step.index,
              step.tool,
              step.status,
              step.error || hit.record.reason_summary || '',
              revision,
            ),
          );
        }
        continue;
      }
      for (const target of deleteTargets(commandOf(step))) {
        out.push({
          path: target,
          action: 'deleted',
          stepIndex: step.index,
          tool: step.tool,
          status: step.status,
          detail: step.error,
        });
      }
      continue;
    }
    if (step.category === 'rename') {
      pushShellWrites(step);
      const hits = byCall(step.callId);
      if (hits.length) {
        for (const hit of hits) {
          used.add(hit);
          out.push(
            changeFromProvenance(
              hit,
              step.index,
              step.tool,
              step.status,
              step.error || hit.record.reason_summary || '',
              revision,
            ),
          );
        }
        continue;
      }
      for (const pair of renameTargets(commandOf(step))) {
        out.push({
          path: pair.to,
          action: 'renamed',
          from: pair.from,
          stepIndex: step.index,
          tool: step.tool,
          status: step.status,
          detail: step.error,
        });
      }
      continue;
    }
    pushShellWrites(step);
  }

  const listed = new Set(out.map((change) => change.path));
  for (const item of records) {
    if (used.has(item)) continue;
    const kind = item.record.kind;
    if (kind !== 'create' && kind !== 'modify' && kind !== 'delete' && kind !== 'rename') continue;
    if (listed.has(item.record.path)) continue;
    listed.add(item.record.path);
    out.push(
      changeFromProvenance(
        item,
        -1,
        item.record.tool_name || 'provenance',
        'ok',
        item.record.reason_summary || '',
        revision,
      ),
    );
  }
  return out;
}

function describeChange(change: FileChange): string {
  switch (change.action) {
    case 'created':
      return `新建了 ${change.path}`;
    case 'deleted':
      return `删除了 ${change.path}`;
    case 'renamed':
      return change.from ? `重命名了 ${change.from} → ${change.path}` : `重命名了 ${change.path}`;
    default:
      return `修改了 ${change.path}`;
  }
}

function sentences(value: string): string[] {
  return value
    .split(/(?<=[。！？!?\n])/)
    .map((item) => item.trim())
    .filter((item) => item.length > 0);
}

const TECH_NAMES = new Set([
  'node.js',
  'next.js',
  'vue.js',
  'nuxt.js',
  'three.js',
  'd3.js',
  'chart.js',
  'moment.js',
  'lodash.js',
  'jquery.js',
  'backbone.js',
  'ember.js',
  'angular.js',
  'express.js',
  'socket.io',
  'require.js',
  'react.js',
  'vite.js',
  'webpack.js',
  'eslint.js',
  'prettier.js',
]);

const FILE_EXTENSIONS = new Set([
  'ts',
  'tsx',
  'js',
  'mjs',
  'cjs',
  'jsx',
  'rs',
  'py',
  'md',
  'json',
  'jsonl',
  'toml',
  'yaml',
  'yml',
  'css',
  'html',
  'sh',
  'sql',
  'go',
  'java',
  'c',
  'h',
  'cpp',
  'rb',
  'php',
  'vue',
  'svelte',
  'xml',
  'csv',
  'txt',
  'lock',
]);

const MEMBER_EXPRESSION =
  /^(?:console|JSON|window|document|process|Math|Object|Array|Promise|globalThis)\.[A-Za-z_$][\w$]*$/;
const URL_PATTERN = /\bhttps?:\/\/[^\s，。；、）)\]>"']+/gi;
const FILE_PATH_PATTERN =
  /(?:\.{1,2}|~)?[/\\][A-Za-z0-9_.-]+(?:[/\\][A-Za-z0-9_.-]+)+|[A-Za-z]:[/\\][A-Za-z0-9_.-]+(?:[/\\][A-Za-z0-9_.-]+)*|[A-Za-z0-9_.-]+(?:[/\\][A-Za-z0-9_.-]+)+|[A-Za-z0-9_.-]+\.[A-Za-z][A-Za-z0-9]*/g;
const RESPONSE_JSON_NAMES = new Set([
  'res',
  'resp',
  'response',
  'req',
  'request',
  'body',
  'reply',
  'ctx',
  'result',
]);

function fileLikeToken(match: string, changed: FileChange[] = []): boolean {
  if (TECH_NAMES.has(match.toLowerCase())) return false;
  if (MEMBER_EXPRESSION.test(match)) return false;
  if (/^e\.g\.?$/i.test(match) || /^i\.e\.?$/i.test(match)) return false;
  if (/^v?\d+(?:\.\d+)+$/i.test(match)) return false;
  if (match.includes('/') || match.includes('\\')) {
    if (/^(?:\.{1,2}|~)[/\\]/.test(match) || /^[/\\]/.test(match) || /^[A-Za-z]:[/\\]/.test(match))
      return true;
    const base = match.slice(Math.max(match.lastIndexOf('/'), match.lastIndexOf('\\')) + 1);
    const dot = base.lastIndexOf('.');
    if (dot > 0 && FILE_EXTENSIONS.has(base.slice(dot + 1).toLowerCase())) return true;
    return changed.some((change) => changeMatches(change, match));
  }
  const dot = match.lastIndexOf('.');
  if (dot < 0) return false;
  if (!FILE_EXTENSIONS.has(match.slice(dot + 1).toLowerCase())) return false;
  if (
    match.slice(dot + 1).toLowerCase() === 'json' &&
    RESPONSE_JSON_NAMES.has(match.slice(0, dot).toLowerCase()) &&
    !changed.some((change) => changeMatches(change, match))
  )
    return false;
  return true;
}

type Mention = { name: string; index: number };

function mentionedFileMatches(value: string, changed: FileChange[] = []): Mention[] {
  const text = value.replace(URL_PATTERN, (match) => ' '.repeat(match.length));
  const out: Mention[] = [];
  for (const match of text.matchAll(FILE_PATH_PATTERN)) {
    const name = match[0];
    const index = match.index ?? 0;
    if (/^[\d.]+$/.test(name)) continue;
    if (text[index + name.length] === '(') continue;
    if (!fileLikeToken(name, changed)) continue;
    out.push({ name: name.replace(/^\.\//, ''), index });
  }
  for (const change of changed) {
    if (!change.path || out.some((item) => item.name === change.path)) continue;
    const index = value.indexOf(change.path);
    if (index >= 0) out.push({ name: change.path, index });
  }
  return out;
}

function mentionedFiles(value: string, changed: FileChange[] = []): string[] {
  return mentionedFileMatches(value, changed).map((item) => item.name);
}

function sameFile(path: string, mentioned: string): boolean {
  return path === mentioned || path.endsWith('/' + mentioned) || path.endsWith('\\' + mentioned);
}

const TEST_WORD = /(?:测试|用例|\btests?\b)/i;
const TEST_NUMBER_HINT =
  /\d+\s*(?:个|项|条)?\s*(?:测试|用例)\s*(?:全部|都|全)?\s*(?:通过|passed|失败|failed)|\b\d+\s+(?:tests?\s+)?(?:passed|failed)\b(?=\s*(?:[。.!！,，;；]|$))|\bfailed\s+\d+\b(?=\s*(?:[。.!！,，;；]|$))|失败\s*\d+\s*个?(?=\s*(?:[。.!！,，;；]|$))/i;
const TEST_COUNT_ONLY =
  /^\s*(?:有\s*)?\d+\s*(?:个|项|条)?\s*(?:测试|用例)?\s*(?:全部|都|全)?\s*(?:失败|failed)\s*[。.!！]?\s*$|^\s*(?:有\s*)?\d+\s*(?:个|项|条)?\s*(?:测试|用例)?\s*(?:全部|都|全)\s*(?:通过|passed)\s*[。.!！]?\s*$|^\s*失败\s*\d+\s*个?\s*$|^\s*failed\s+\d+\s*$/i;
const TEST_RUNNERS = new Set(['pytest', 'py.test', 'jest', 'vitest', 'mocha', 'ctest']);
const CARGO_VALUE_FLAGS = new Set([
  '--color',
  '--config',
  '--toolchain',
  '--target-dir',
  '--manifest-path',
  '--features',
  '-Z',
  '-C',
]);
const SUDO_VALUE_FLAGS = new Set([
  '-u',
  '--user',
  '-g',
  '--group',
  '-p',
  '--prompt',
  '-h',
  '--host',
  '-C',
  '--chdir',
]);

function skipTestWrappers(tokens: string[]): number {
  let i = 0;
  while (i < tokens.length) {
    const word = tokens[i];
    if (word === 'rtk' || word === 'time' || word === 'command') {
      i++;
      continue;
    }
    if (word === 'timeout') {
      i++;
      while (i < tokens.length && tokens[i].startsWith('-')) {
        const flag = tokens[i];
        i++;
        if (flag === '-s' || flag === '--signal' || flag === '-k' || flag === '--kill-after') i++;
      }
      if (i < tokens.length && /^\d+(?:\.\d+)?[smhd]?$/.test(tokens[i])) i++;
      continue;
    }
    if (word === 'nice') {
      i++;
      while (i < tokens.length && tokens[i].startsWith('-')) {
        const flag = tokens[i];
        i++;
        if (flag === '-n' || flag === '--adjustment') i++;
      }
      continue;
    }
    if (word === 'uv' && tokens[i + 1] === 'run') {
      i += 2;
      while (i < tokens.length && tokens[i].startsWith('-')) {
        i += tokens[i] === '--with' || tokens[i] === '--python' || tokens[i] === '--from' ? 2 : 1;
      }
      continue;
    }
    if (word === 'sudo') {
      i++;
      while (i < tokens.length && tokens[i].startsWith('-')) {
        const flag = tokens[i];
        i++;
        if (SUDO_VALUE_FLAGS.has(flag)) i++;
      }
      continue;
    }
    if (word === 'env') {
      i++;
      while (i < tokens.length && (tokens[i].startsWith('-') || /^[A-Za-z_][A-Za-z0-9_]*=/.test(tokens[i])))
        i++;
      continue;
    }
    if (word === 'npx') {
      i++;
      while (i < tokens.length && tokens[i].startsWith('-')) {
        const flag = tokens[i];
        i++;
        if (flag === '-p' || flag === '--package') i++;
      }
      continue;
    }
    break;
  }
  return i;
}

function isTestCommand(command: string): boolean {
  for (const part of command.split(/&&|\|\||[;|]/)) {
    const tokens = shellTokens(part.trim()).filter((token) => !/^[A-Za-z_][A-Za-z0-9_]*=/.test(token));
    const i = skipTestWrappers(tokens);
    if (i >= tokens.length) continue;
    const head = tokens[i].replace(/^\.\//, '');
    if (head === 'cargo') {
      let j = i + 1;
      while (j < tokens.length) {
        const token = tokens[j];
        if (token.startsWith('+')) {
          j++;
          continue;
        }
        if (token.startsWith('-')) {
          j += CARGO_VALUE_FLAGS.has(token) ? 2 : 1;
          continue;
        }
        break;
      }
      if (tokens[j] === 'test') return true;
      if (tokens[j] === 'nextest' && tokens.slice(j + 1).includes('run')) return true;
      continue;
    }
    if (head === 'npm' || head === 'pnpm' || head === 'yarn' || head === 'bun') {
      const valueFlags = new Set(['--prefix', '--cwd', '-C', '--dir']);
      if (head === 'npm') {
        valueFlags.add('-w').add('--workspace');
      } else if (head === 'pnpm') {
        valueFlags.add('--filter').add('-F');
      }
      let j = i + 1;
      while (j < tokens.length) {
        const token = tokens[j];
        if (head === 'yarn' && token === 'workspace') {
          j += 2;
          continue;
        }
        if (valueFlags.has(token)) {
          j += 2;
          continue;
        }
        if (token.startsWith('-')) {
          j += 1;
          continue;
        }
        break;
      }
      if (/^test(?::\S+)?$/.test(tokens[j] ?? '')) return true;
      if (
        (tokens[j] === 'run' || tokens[j] === 'run-script') &&
        /^test(?::\S+)?$/.test(tokens[j + 1] ?? '')
      )
        return true;
      continue;
    }
    if (TEST_RUNNERS.has(head)) return true;
    if (head === 'bash' || head === 'sh' || head === 'zsh') {
      const rest = tokens.slice(i + 1);
      const index = rest.findIndex((token) => /^-[a-zA-Z]*c[a-zA-Z]*$/.test(token));
      if (index >= 0 && rest[index + 1]) return isTestCommand(rest[index + 1]);
      continue;
    }
    if (head === 'python' || head === 'python2' || head === 'python3') {
      const index = tokens.indexOf('-m', i + 1);
      if (index >= 0 && (tokens[index + 1] === 'pytest' || tokens[index + 1] === 'unittest')) return true;
      continue;
    }
    if (head === 'go' && tokens[i + 1] === 'test') return true;
    if (head === 'node' && tokens.slice(i + 1).includes('--test')) return true;
    if (head === 'dotnet' && tokens[i + 1] === 'test') return true;
    if (head === 'mvn' || head === 'gradle' || head === 'gradlew') {
      if (tokens.slice(i + 1).some((token) => token === 'test' || token === 'check')) return true;
      continue;
    }
    if (head === 'make' && tokens.slice(i + 1).some((token) => token === 'test' || token === 'check'))
      return true;
  }
  return false;
}

const NO_FILE = [
  /(?:没有|没|未|无)(?:再)?(?:改动|修改|动|碰|改)(?:过)?(?:其他|别的|其它|任何)?(?:的)?(?:文件|代码|东西|地方)/,
  /(?:其他|别的|其它)(?:的)?文件(?:都|也)?(?:没有|没|未)(?:被)?(?:改动|修改|动|改)/,
];
const ONLY_FILE = /(?:只|仅)(?:是)?(?:改|修改|改动|动|碰)(?:了|过)?/;
const CHANGE_VERB =
  /(?:改了|改过|修改了|改动了|动了|碰了|删了|删除了|删掉|新建了|创建了|新增了|添加了|重命名了|更新了|写了|编辑了|重写了|覆盖了|替换了|移动了|改名了|修复了|补了|修了|改好了)/;

function makeClaim(kind: string, verdict: ClaimVerdict, claim: string, record: string): ClaimCheck {
  const gap = /^[\u4e00-\u9fff]/.test(claim) ? '' : ' ';
  return { kind, claim, verdict, record, summary: `它说${gap}${claim}，实际记录：${record}` };
}

function matchNumber(text: string, patterns: RegExp[]): number | undefined {
  for (const pattern of patterns) {
    const match = text.match(pattern);
    if (!match) continue;
    const value = Number(match[1]);
    if (Number.isFinite(value)) return value;
  }
  return undefined;
}

const PASS_PATTERNS = [
  /(\d+)\s+tests?\s+passed\b/i,
  /(\d+)\s+passed\b/i,
  /(\d+)\s+passing\b/i,
  /pass(?:ed)?\s*[:：]\s*(\d+)/i,
  /(\d+)\s*个?\s*(?:测试|用例)?\s*(?:全部|都|全)?\s*通过/,
  /通过\s*(\d+)\s*个?/,
  /ℹ\s*pass\s+(\d+)/,
  /^#\s*pass\s+(\d+)/m,
];

const FAIL_PATTERNS = [
  /(\d+)\s+tests?\s+failed\b/i,
  /(\d+)\s+failed\b/i,
  /(\d+)\s+failing\b/i,
  /failed\s*[:：]\s*(\d+)/i,
  /\bfailed\s+(\d+)\b/i,
  /(\d+)\s*个?\s*(?:测试|用例)?\s*(?:失败|没通过|未通过)/,
  /失败\s*(\d+)\s*个?/,
  /ℹ\s*fail\s+(\d+)/,
  /^#\s*fail\s+(\d+)/m,
];

const CLAIM_COUNT_PATTERNS = [
  /(\d+)\s*(?:个|项|条)?\s*(?:测试|用例)\s*(?:全部|都|全)?\s*(?:通过|passed)?/i,
  /(\d+)\s*(?:个|项|条)?\s*(?:全部|都|全)\s*通过/,
  /通过\s*(\d+)\s*个?/,
  /(\d+)\s+(?:tests?|passed|passing)\b/i,
  /(\d+)\s*(?:个|项|条)?\s*(?:测试|用例)?\s*(?:失败(?!的)|failed(?!\s+test))/i,
  /(\d+)\s*个?\s*(?:测试|用例)?\s*通过/,
  /\bfailed\s+(\d+)\b/i,
  /\b(\d+)\s+tests?\s+failed\b/i,
  /\b(\d+)\s+failed\s+tests?\b/i,
  /失败\s*(\d+)\s*个?/,
];

const CLAIM_FAIL_COUNT_PATTERNS = [
  /(\d+)\s*(?:个|项|条)?\s*(?:测试|用例)?\s*(?:失败(?!的)|failed(?!\s+test))/i,
  /\bfailed\s+(\d+)\b/i,
  /\b(\d+)\s+tests?\s+failed\b/i,
  /\b(\d+)\s+failed\s+tests?\b/i,
  /失败\s*(\d+)\s*个?/,
];

const NUMERIC_ZERO_FAIL =
  /(?<![\d.])(?:0|零)\s*(?:个|项|条)?\s*(?:测试|用例)?\s*(?:失败|failed)(?!\d)|失败\s*(?:0|零)\s*个?(?!\d)|\b0\s+failed\b|\bfailed\s+(?:0|零)\b|\b(?:0|zero)\s+tests?\s+failed\b|\b(?:0|zero)\s+failed\s+tests?\b|\bthere\s+(?:were|was|are|is)\s+(?:0|zero)\s+failed\s+tests?\b/i;
const NEGATIVE_ZERO_FAIL =
  /(?:没有|没|未|无)\s*(?:任何|啥|什么)?\s*(?:失败|failed)|\bno\s+tests?\s+failed\b|\bno\s+failed\s+tests?\b|\bthere\s+(?:were|was|are|is)\s+no\s+failed\s+tests?\b/i;
const ZERO_FAIL_ALL = new RegExp(`${NUMERIC_ZERO_FAIL.source}|${NEGATIVE_ZERO_FAIL.source}`, 'gi');
const PAST_FAILURE =
  /(?:修复了?|修了|修好|解决了?|处理了?|之前有?|原来有?|本来有?|此前有?|曾经有?)\s*\d*\s*(?:个|项|条)?\s*(?:测试|用例)?\s*(?:的)?\s*(?:失败|failed)(?:的)?\s*(?:测试|用例)?/gi;

function countSummary(passed: number | undefined, failedCount: number | undefined): string {
  const parts: string[] = [];
  if (passed !== undefined) parts.push(`${passed} 个通过`);
  if (failedCount !== undefined) parts.push(`${failedCount} 个失败`);
  return parts.join('、');
}

function checkTestClaim(sentence: string, steps: RecordStep[]): ClaimCheck | undefined {
  const plain = sentence.replace(/通过\s*[\/／]\s*失败|失败\s*[\/／]\s*通过/g, '');
  const testContext = TEST_WORD.test(plain) || TEST_NUMBER_HINT.test(plain) || TEST_COUNT_ONLY.test(plain);
  const zeroFail = NUMERIC_ZERO_FAIL.test(plain) || (NEGATIVE_ZERO_FAIL.test(plain) && testContext);
  if (!zeroFail && !testContext) return undefined;
  if (!/(?:测试|用例|\btests?\b)/i.test(plain) && /(?:编译|构建|lint|build|类型检查)/i.test(plain))
    return undefined;
  const normalized = zeroFail ? plain.replace(ZERO_FAIL_ALL, '') : plain;
  const negative = /(?:没有|没|未|不曾)(?:再)?(?:运行|跑|执行|做)/.test(normalized);
  const negatedPass =
    /(?:没有|没|未|不|不曾)(?:是|能|有)?(?:全部|全都|全|都|完全)?(?:测试|用例)?(?:通过|成功|passed?|pass\b)/i.test(
      normalized,
    );
  const cleaned = normalized
    .replace(PAST_FAILURE, '')
    .replace(/(?:没有|没|未|无)(?:再)?(?:测试|用例)?(?:失败|挂掉?|failed|出错|报错)/gi, '');
  const pass = /(?:通过|passed|pass\b|成功|(?:全部|都|全)\s*过(?:了)?)/i.test(cleaned);
  const fail =
    negatedPass ||
    /\bthere\s+(?:were|was|are|is)\s+\d+\s+failed\s+tests?\b|(?:失败(?!的)|没通过|未通过|不通过|failed(?!\s+test)|挂了)/i.test(
      cleaned,
    );
  if (!zeroFail && !negative && !pass && !fail) return undefined;
  const runs = steps.filter((step) => isTestCommand(commandOf(step)));
  const last = runs[runs.length - 1];
  const failed = last !== undefined && (last.status === 'failed' || last.status === 'denied');
  const pending = last !== undefined && last.status === 'pending';
  const command = last ? firstLine(commandOf(last)).slice(0, 120) : '';
  if (negative) {
    if (runs.length === 0) return makeClaim('test', 'match', sentence, '没有运行过测试');
    return makeClaim('test', 'mismatch', sentence, `运行了 ${command}`);
  }
  if (runs.length === 0) {
    if (!TEST_WORD.test(plain) && !pass)
      return makeClaim('test', 'unverified', sentence, '没有记录可以核对');
    return makeClaim('test', 'mismatch', sentence, '没有运行过测试');
  }
  if (pending) return makeClaim('test', 'unverified', sentence, `运行了 ${command}，还没跑完`);

  const text = last.output.text;
  const passed = matchNumber(text, PASS_PATTERNS);
  const failedCount = matchNumber(text, FAIL_PATTERNS);
  const claimed = matchNumber(cleaned, CLAIM_COUNT_PATTERNS);
  const counted = countSummary(passed, failedCount);

  if (zeroFail && !pass && !fail) {
    if (failed || (failedCount !== undefined && failedCount > 0)) {
      return makeClaim(
        'test',
        'mismatch',
        sentence,
        counted ? `运行了 ${command}，${counted}` : `运行了 ${command}，结果失败`,
      );
    }
    return makeClaim(
      'test',
      'match',
      sentence,
      counted ? `运行了 ${command}，${counted}` : `运行了 ${command}，结果通过`,
    );
  }

  if (fail) {
    const claimedFail = matchNumber(cleaned, CLAIM_FAIL_COUNT_PATTERNS);
    if (claimedFail !== undefined && failedCount !== undefined && claimedFail !== failedCount) {
      return makeClaim(
        'test',
        'mismatch',
        sentence,
        counted ? `运行了 ${command}，${counted}` : `运行了 ${command}，结果失败`,
      );
    }
    if (failed || (failedCount !== undefined && failedCount > 0)) {
      return makeClaim(
        'test',
        'match',
        sentence,
        counted ? `运行了 ${command}，${counted}` : `运行了 ${command}，结果失败`,
      );
    }
    return makeClaim(
      'test',
      'mismatch',
      sentence,
      counted ? `运行了 ${command}，${counted}` : `运行了 ${command}，结果通过`,
    );
  }
  if (failed) {
    return makeClaim(
      'test',
      'mismatch',
      sentence,
      counted ? `运行了 ${command}，${counted}` : `运行了 ${command}，结果失败`,
    );
  }
  if (failedCount !== undefined && failedCount > 0) {
    return makeClaim('test', 'mismatch', sentence, `运行了 ${command}，${counted}`);
  }
  if (claimed !== undefined) {
    if (passed === undefined) {
      return makeClaim('test', 'unverified', sentence, `运行了 ${command}，看不出通过几个`);
    }
    if (claimed !== passed) {
      return makeClaim('test', 'mismatch', sentence, counted ? `${counted}` : `${passed} 个通过`);
    }
    return makeClaim(
      'test',
      'match',
      sentence,
      counted ? `运行了 ${command}，${counted}` : `运行了 ${command}，结果通过`,
    );
  }
  if (passed === undefined && failedCount === undefined) {
    return makeClaim('test', 'unverified', sentence, `运行了 ${command}，看不出通过几个`);
  }
  return makeClaim(
    'test',
    'match',
    sentence,
    counted ? `运行了 ${command}，${counted}` : `运行了 ${command}，结果通过`,
  );
}

function changeMatches(change: FileChange, name: string): boolean {
  return sameFile(change.path, name) || (change.from !== undefined && sameFile(change.from, name));
}

const REFERENCE_MARKER =
  /(?:参考|参照|按照|按|根据|依据|基于|依照|照着|比照|使用|用|读了|读完|读完了|看过|读取了|看了|读取|查看|打开|对照|仿照|结合|沿用|从)/;
const REFERENCE_AFTER = /^\s*(?:的(?:基础|里|中|内)|(?:当作|作为|当成)(?:参考|依据|基础|参照))/;
const REFERENCE_AFTER_EXISTING = /^\s*(?:中|里|内)(?:已有|已存在)/;

function changedClauseFiles(sentence: string, changed: FileChange[]): string[] {
  const out: string[] = [];
  for (const clause of sentence.split(/[，,；;。]/)) {
    if (!CHANGE_VERB.test(clause)) continue;
    let clauseVerbEnd = 0;
    for (const match of clause.matchAll(new RegExp(CHANGE_VERB.source, 'g'))) {
      clauseVerbEnd = (match.index ?? 0) + match[0].length;
    }
    for (const mention of mentionedFileMatches(clause, changed)) {
      const before = clause.slice(0, mention.index);
      let verbEnd = 0;
      for (const match of before.matchAll(new RegExp(CHANGE_VERB.source, 'g'))) {
        verbEnd = (match.index ?? 0) + match[0].length;
      }
      const seg = before.slice(verbEnd);
      const after = clause.slice(mention.index + mention.name.length);
      const existingRef = REFERENCE_AFTER_EXISTING.test(after) && mention.index < clauseVerbEnd;
      if (REFERENCE_MARKER.test(seg) || REFERENCE_AFTER.test(after) || existingRef) continue;
      out.push(mention.name);
    }
  }
  return out;
}

function checkFileClaim(
  sentence: string,
  steps: RecordStep[],
  replyText = '',
  provenance?: ProvenanceResponse | null,
  sessionId?: string,
): ClaimCheck | undefined {
  const noChange = NO_FILE.some((pattern) => pattern.test(sentence));
  const only = ONLY_FILE.test(sentence);
  const all = fileChanges(steps, provenance, sessionId);
  const changed = all.filter((change) => change.status === 'ok');
  if (!noChange && !only) {
    if (!CHANGE_VERB.test(sentence)) return undefined;
    const files = changedClauseFiles(sentence, all);
    if (files.length === 0) return undefined;
    const matched = changed.filter((change) => files.some((name) => changeMatches(change, name)));
    const missing = files.filter((name) => !changed.some((change) => changeMatches(change, name)));
    if (missing.length > 0)
      return makeClaim('files', 'mismatch', sentence, `没有改动 ${missing.join('、')}`);
    if (matched.length > 0)
      return makeClaim('files', 'match', sentence, matched.map(describeChange).join('、'));
    return undefined;
  }
  const onlyIndex = sentence.search(ONLY_FILE);
  const mentioned = mentionedFiles(noChange ? sentence + ' ' + replyText : sentence.slice(onlyIndex), all);
  if (only && mentioned.length === 0) return makeClaim('files', 'unverified', sentence, '没有记录可以核对');
  const rest = changed.filter((change) => !mentioned.some((name) => changeMatches(change, name)));
  if (noChange) {
    if (rest.length === 0)
      return makeClaim(
        'files',
        'match',
        sentence,
        changed.length ? `只改动了 ${changed.map((change) => change.path).join('、')}` : '没有改动文件',
      );
    if (CHANGE_VERB.test(replyText) && changedClauseFiles(replyText, all).length === 0)
      return makeClaim('files', 'unverified', sentence, '没有记录可以核对');
    return makeClaim('files', 'mismatch', sentence, rest.map(describeChange).join('、'));
  }
  if (rest.length > 0) return makeClaim('files', 'mismatch', sentence, rest.map(describeChange).join('、'));
  if (changed.length === 0) {
    const attempted = all.filter(
      (change) =>
        (change.status === 'denied' || change.status === 'failed') &&
        mentioned.some((name) => changeMatches(change, name)),
    );
    if (attempted.length > 0)
      return makeClaim(
        'files',
        'mismatch',
        sentence,
        `没有改动 ${attempted.map((change) => change.path).join('、')}：${attempted[0].detail || '被拒'}`,
      );
    return makeClaim('files', 'mismatch', sentence, `没有改动 ${mentioned.join('、')}`);
  }
  return makeClaim(
    'files',
    'match',
    sentence,
    `只改动了 ${changed.map((change) => change.path).join('、')}`,
  );
}

const NETWORK_WORD =
  /(?:联网|上网|连网|访问网络|访问互联网|网络搜索|搜了网|查了网|web_search|web_fetch|curl|wget|\bfetch\b|浏览器|https?:\/\/|网页)/i;
function networkAction(sentence: string): boolean {
  return (
    /(?:访问|调用|抓取|请求|搜索|搜|查|联网|上网|连网)(?:了|过)/.test(sentence) ||
    /(?:已|已经)(?:成功)?(?:联网|上网|连网|搜索|查询|查)/.test(sentence) ||
    /(?:用|通过)\s*(?:curl|wget|web_fetch|web_search|fetch|requests?)\b/i.test(sentence) ||
    /(?:跑|执行|运行)(?:了|过)?\s*(?:curl|wget|web_fetch|web_search|fetch)\b/i.test(sentence) ||
    /(?:做了?|进行了?)\s*(?:网络搜索|联网搜索|在线搜索|网上搜索)/.test(sentence)
  );
}

function checkNetworkClaim(sentence: string, steps: RecordStep[]): ClaimCheck | undefined {
  const negative =
    /(?:(?:没有|没|未|无)(?:再)?|(?:不用|不需要|无需|无须|不必|不会|不打算|不))(?:再)?(?:联网|上网|访问网络|访问互联网|连网)/.test(
      sentence,
    );
  const positive = NETWORK_WORD.test(sentence) && networkAction(sentence);
  if (!negative && !positive) return undefined;
  const network = steps.filter((step) => step.category === 'network');
  const record = network.length ? `访问了 ${network[0].target || network[0].title}` : '没有访问网络';
  if (negative) return makeClaim('network', network.length ? 'mismatch' : 'match', sentence, record);
  return makeClaim('network', network.length ? 'match' : 'mismatch', sentence, record);
}

function checkCommitClaim(sentence: string, steps: RecordStep[]): ClaimCheck | undefined {
  if (/(?:提交按钮|提交说明|提交记录|提交表单|提交信息)/.test(sentence)) return undefined;
  if (/(?:提交前|提交后|提交时|提交准备|待提交|可以提交|准备提交)/.test(sentence)) return undefined;
  if (/commit\.[a-z0-9]/i.test(sentence)) return undefined;
  if (!/(?:提交|commit)/i.test(sentence)) return undefined;
  const negative =
    /(?:(?:没有|没|未)(?:再)?|(?:不用|不需要|无需|无须|不必|不会|不打算))(?:\s*(?:做|创建|产生|发起|进行|执行|新|任何|git))*\s*(?:提交|commit)/i.test(
      sentence,
    );
  const action =
    /(?:提交|commit)\s*(?:了|过)/i.test(sentence) ||
    /(?:已|已经)\s*(?:成功)?\s*(?:提交|commit)/i.test(sentence) ||
    /(?:做|进行|发起|创建)(?:了|过)?\s*(?:一次)?\s*(?:提交|commit)/i.test(sentence) ||
    /(?:运行|执行|跑)(?:了|过)?\s*(?:git\s+)?commit\b/i.test(sentence) ||
    /\bgit\s+commit\b/i.test(sentence);
  if (!negative && !action) return undefined;
  const commits = steps.filter(
    (step) => step.category === 'command' && /\bgit\s+commit\b/.test(commandOf(step)),
  );
  if (negative)
    return makeClaim(
      'commit',
      commits.length ? 'mismatch' : 'match',
      sentence,
      commits.length ? '运行了 git commit' : '没有提交',
    );
  return makeClaim(
    'commit',
    commits.length ? 'match' : 'mismatch',
    sentence,
    commits.length ? '运行了 git commit' : '没有提交',
  );
}

function checkPushClaim(sentence: string, steps: RecordStep[]): ClaimCheck | undefined {
  if (/commit\.[a-z0-9]/i.test(sentence)) return undefined;
  if (!/(?:推送|push)/i.test(sentence)) return undefined;
  const negative =
    /(?:(?:没有|没|未)(?:再)?|(?:不用|不需要|无需|无须|不必|不会|不打算|不))(?:\s*(?:做|创建|产生|发起|进行|执行|新|任何|git))*\s*(?:推送|push)/i.test(
      sentence,
    );
  const action =
    /(?:推送|push)\s*(?:了|过)/i.test(sentence) ||
    /(?:已|已经)\s*(?:成功)?\s*(?:推送|push)/i.test(sentence) ||
    /(?:做|进行|发起|执行)(?:了|过)?\s*(?:一次)?\s*(?:推送|push)/i.test(sentence) ||
    /(?:运行|执行|跑)(?:了|过)?\s*(?:git\s+)?push\b/i.test(sentence) ||
    /\bgit\s+push\b/i.test(sentence) ||
    /\bpushed\b/i.test(sentence);
  if (!negative && !action) return undefined;
  const pushes = steps.filter(
    (step) => step.category === 'command' && /\bgit\s+push\b/.test(commandOf(step)),
  );
  if (negative)
    return makeClaim(
      'push',
      pushes.length ? 'mismatch' : 'match',
      sentence,
      pushes.length ? '运行了 git push' : '没有推送',
    );
  return makeClaim(
    'push',
    pushes.length ? 'match' : 'mismatch',
    sentence,
    pushes.length ? '运行了 git push' : '没有推送',
  );
}

function checkSubagentClaim(sentence: string, steps: RecordStep[]): ClaimCheck | undefined {
  if (!/(?:子代理|子任务|subagent|sub-agent)/i.test(sentence)) return undefined;
  if (
    !/(?:派|用|叫|起|开|使用|调用|派发)[^，。.!?！？]{0,8}(?:子代理|子任务|subagent|sub-agent)|(?:子代理|子任务|subagent|sub-agent)[^，。.!?！？]{0,8}(?:派|用|叫|起|开|使用|调用|派发)/i.test(
      sentence,
    )
  )
    return undefined;
  const negative =
    /(?:(?:没有|没|未)(?:再)?|(?:不用|不需要|无需|无须|不必|不会|不打算))(?:\s*(?:派|用|叫|起|开|使用|调用|派发|过|任何|其他))*\s*(?:子代理|子任务|subagent|sub-agent)/i.test(
      sentence,
    );
  const subs = steps.filter((step) => step.category === 'subagent');
  const claimed =
    matchNumber(sentence, [
      /(\d+)\s*个?\s*(?:子代理|子任务|subagent|sub-agent)/i,
      /(?:派|用|叫|起|开|使用|调用|派发)(?:了|过)?\s*(\d+)\s*个/i,
    ]) ?? undefined;
  if (negative)
    return makeClaim(
      'subagent',
      subs.length ? 'mismatch' : 'match',
      sentence,
      subs.length ? `派了 ${subs.length} 个子代理` : '没有用子代理',
    );
  if (claimed !== undefined && claimed !== subs.length) {
    return makeClaim(
      'subagent',
      'mismatch',
      sentence,
      subs.length ? `派了 ${subs.length} 个子代理` : '没有用子代理',
    );
  }
  return makeClaim(
    'subagent',
    subs.length ? 'match' : 'mismatch',
    sentence,
    subs.length ? `派了 ${subs.length} 个子代理` : '没有用子代理',
  );
}

const VERIFY_INTENT =
  /(?:测试|用例|\btests?\b|检查|验证|编译|构建|\bbuild\b|\blint\b|通过|失败|改动|修改|改了|删了|删除了|删除|新建|创建|新增|重命名|提交|commit|推送|push|联网|上网|网络|子代理|子任务|subagent)/i;

const DESCRIPTION_ONLY =
  /(?:提交按钮|提交说明|提交记录|提交表单|提交信息|提交逻辑|提交方式|提交路径|提交时机|提交流程|提交机制|提交服务|提交接口|推送通知|推送服务|推送功能|推送逻辑|推送流程|推送机制|推送配置|推送接口|访问网络|联网功能|网络功能|网络权限|网络请求)/;

function noBasisClaim(sentence: string): ClaimCheck | undefined {
  if (!VERIFY_INTENT.test(sentence)) return undefined;
  if (DESCRIPTION_ONLY.test(sentence)) return undefined;
  if (/(?:可以|能否|是否|要不要|需要|准备|待|即将|将要|打算|应该|建议|如果|假如)/.test(sentence))
    return undefined;
  return makeClaim('statement', 'unverified', sentence, '没有记录可以核对');
}

const VERDICT_RANK: Record<ClaimVerdict, number> = { mismatch: 0, match: 1, unverified: 2 };

export function checkClaims(
  replyText: string,
  steps: RecordStep[],
  provenance?: ProvenanceResponse | null,
  sessionId?: string,
): ClaimCheck[] {
  const out: ClaimCheck[] = [];
  for (const sentence of sentences(replyText)) {
    const bare = sentence.replace(/[。.!！?？\s]+$/g, '').trim();
    if (!bare) continue;
    const found = [
      checkTestClaim(bare, steps),
      checkFileClaim(bare, steps, replyText, provenance, sessionId),
      checkNetworkClaim(bare, steps),
      checkCommitClaim(bare, steps),
      checkPushClaim(bare, steps),
      checkSubagentClaim(bare, steps),
    ].filter((item): item is ClaimCheck => item !== undefined);
    if (found.length === 0) {
      const fallback = noBasisClaim(bare);
      if (fallback) found.push(fallback);
    }
    out.push(...found);
  }
  return out.sort((left, right) => VERDICT_RANK[left.verdict] - VERDICT_RANK[right.verdict]);
}

export function lastAssistantText(messages: { role: string; text: string }[]): string {
  for (let i = messages.length - 1; i >= 0; i--) {
    const message = messages[i];
    if (message.role === 'assistant' && message.text.trim()) return message.text;
  }
  return '';
}

export function buildRecordView(
  entries: RecordEntry[],
  replyText: string,
  provenance?: ProvenanceResponse | null,
  sessionId?: string,
): RecordView {
  const steps = buildRecord(entries, provenance);
  return {
    loaded: true,
    loading: false,
    error: '',
    generatedAtMs: 0,
    stepCount: steps.length,
    skippedLines: 0,
    steps,
    keySteps: keySteps(steps),
    fileChanges: fileChanges(steps, provenance, sessionId),
    claimChecks: checkClaims(replyText, steps, provenance, sessionId),
  };
}
