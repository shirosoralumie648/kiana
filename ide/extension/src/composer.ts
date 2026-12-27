// 输入框引用标签和图片附件的纯逻辑：不依赖 vscode，方便单测。

export type ComposerTagKind =
  | 'file'
  | 'folder'
  | 'current'
  | 'selection'
  | 'symbol'
  | 'diagnostic'
  | 'diff'
  | 'image';

export type ComposerTag = {
  id: string;
  kind: ComposerTagKind;
  label: string;
  path?: string;
  start?: number;
  end?: number;
  line?: number;
  text?: string;
  token?: string;
  mediaType?: string;
  dataUrl?: string;
  chars?: number;
};

export type PromptAttachment = { attachment_ref: string; media_type: string };

export const MAX_REFS = 32;
export const MAX_SELECTION = 32 * 1024;
export const MAX_IMAGE_BYTES = 4_718_592;
export const MAX_IMAGES = 8;
export const MAX_MESSAGE_CHARS = 32000;

const KINDS = new Set<ComposerTagKind>([
  'file',
  'folder',
  'current',
  'selection',
  'symbol',
  'diagnostic',
  'diff',
  'image',
]);

const BLOCKED_SEGMENTS = new Set([
  '',
  '.',
  '..',
  '.git',
  '.kiana',
  'node_modules',
  'target',
  '.venv',
  '__pycache__',
]);

export function validRefPath(path: string): boolean {
  if (!path || path.startsWith('~') || path.startsWith('/')) return false;
  if (/[\\":]/.test(path)) return false;
  if (/[\u0000-\u001f\u007f]/.test(path)) return false;
  return path.split('/').every((part) => !BLOCKED_SEGMENTS.has(part));
}

const SENSITIVE_NAMES = new Set(['.env', '.npmrc', '.pypirc', '.netrc', '.htpasswd']);
const SENSITIVE_DIRS = new Set(['.ssh', '.aws', '.gnupg']);

// 与 extension/media/panel.js 的 isSensitive 同一套规则（两份代码，改一处要同步改另一处）。
export function isSensitivePath(path: string): boolean {
  const parts = path
    .split('/')
    .filter(Boolean)
    .map((part) => part.toLowerCase());
  if (parts.some((part) => SENSITIVE_DIRS.has(part))) return true;
  const base = parts[parts.length - 1] ?? '';
  if (SENSITIVE_NAMES.has(base)) return true;
  if (base.startsWith('.env.') && !/^\.env\.(example|sample|template|dist|defaults?)$/.test(base)) {
    return true;
  }
  if (/\.(pem|key|p12|pfx|jks|keystore)$/.test(base)) return true;
  if (/^id_(rsa|dsa|ecdsa|ed25519)/.test(base)) return true;
  return /(credentials?|secrets?)/.test(base);
}

export function selectionToken(path: string, start: number, end: number): string {
  const token = `@${path}:${start}-${end}`;
  return /\s/.test(token) ? `"${token}"` : token;
}

export function selectionIncluded(text: string, token: string): boolean {
  let index = text.indexOf(token);
  while (index >= 0) {
    const before = index === 0 || /\s/.test(text[index - 1] ?? '');
    const next = text.charAt(index + token.length);
    if (before && (next === '' || /\s/.test(next) || '。，,！？?!'.includes(next))) return true;
    index = text.indexOf(token, index + 1);
  }
  return false;
}

function stringField(value: unknown): string | undefined {
  return typeof value === 'string' ? value : undefined;
}

function numberField(value: unknown): number | undefined {
  return typeof value === 'number' && Number.isFinite(value) ? value : undefined;
}

export function parseTags(value: unknown): ComposerTag[] {
  if (!Array.isArray(value)) return [];
  const tags: ComposerTag[] = [];
  for (const item of value) {
    if (!item || typeof item !== 'object') continue;
    const raw = item as Record<string, unknown>;
    const kind = raw.kind;
    if (typeof kind !== 'string' || !KINDS.has(kind as ComposerTagKind)) continue;
    const id = stringField(raw.id);
    const label = stringField(raw.label);
    if (!id || !label) continue;
    const tag: ComposerTag = { id, kind: kind as ComposerTagKind, label };
    const path = stringField(raw.path);
    if (path !== undefined) tag.path = path;
    const start = numberField(raw.start);
    if (start !== undefined) tag.start = start;
    const end = numberField(raw.end);
    if (end !== undefined) tag.end = end;
    const line = numberField(raw.line);
    if (line !== undefined) tag.line = line;
    const text = stringField(raw.text);
    if (text !== undefined) tag.text = text;
    const token = stringField(raw.token);
    if (token !== undefined) tag.token = token;
    const mediaType = stringField(raw.mediaType);
    if (mediaType !== undefined) tag.mediaType = mediaType;
    const dataUrl = stringField(raw.dataUrl);
    if (dataUrl !== undefined) tag.dataUrl = dataUrl;
    const chars = numberField(raw.chars);
    if (chars !== undefined) tag.chars = chars;
    tags.push(tag);
  }
  return tags;
}

function tagToken(tag: ComposerTag): string | undefined {
  if (tag.token) return tag.token;
  if (tag.kind === 'selection') {
    if (tag.path && tag.start !== undefined && tag.end !== undefined) {
      return selectionToken(tag.path, tag.start, tag.end);
    }
    return undefined;
  }
  if (!tag.path) return undefined;
  if (tag.line !== undefined) return `@${tag.path}:${tag.line}`;
  return `@${tag.path}`;
}

function imageAttachment(tag: ComposerTag): PromptAttachment | string {
  const mediaType = tag.mediaType ?? '';
  if (!/^image\/[a-z0-9.+-]+$/i.test(mediaType)) return '图片类型不支持。';
  const dataUrl = tag.dataUrl ?? '';
  const comma = dataUrl.indexOf(',');
  if (comma < 0) return '图片数据无效。';
  const metadata = dataUrl.slice(0, comma);
  const data = dataUrl.slice(comma + 1);
  if (metadata !== `data:${mediaType};base64`) return '图片数据与类型不一致。';
  const digits = data.replace(/=+$/, '');
  if (
    !digits ||
    data.length % 4 !== 0 ||
    data.length - digits.length > 2 ||
    !/^[A-Za-z0-9+/]+$/.test(digits)
  ) {
    return '图片数据无效。';
  }
  const bytes = Math.floor((digits.length * 3) / 4);
  if (bytes > MAX_IMAGE_BYTES) return '图片太大，单张最多约 4.5 MiB。';
  return { attachment_ref: dataUrl, media_type: mediaType };
}

export type ComposeResult =
  | { ok: true; text: string; attachments: PromptAttachment[] }
  | { ok: false; error: string };

export function composePrompt(
  text: string,
  tags: ComposerTag[],
  read: (path: string) => string | undefined,
): ComposeResult {
  const refs = tags.filter((tag) => tag.kind !== 'image');
  if (refs.length > MAX_REFS) return { ok: false, error: '待发引用已满，请先发送或移除部分引用。' };
  if (tags.filter((tag) => tag.kind === 'image').length > MAX_IMAGES) {
    return { ok: false, error: '一条消息最多附带 8 张图片，请先移除部分图片。' };
  }
  if (text.length > MAX_MESSAGE_CHARS) return { ok: false, error: '消息太长，最多 32000 字。' };
  let body = text;
  const attachments: PromptAttachment[] = [];
  const blocks: string[] = [];
  let total = 0;
  for (const tag of tags) {
    if (tag.kind === 'image') {
      const attachment = imageAttachment(tag);
      if (typeof attachment === 'string') return { ok: false, error: attachment };
      attachments.push(attachment);
      continue;
    }
    if (tag.kind === 'selection') {
      const path = tag.path ?? '';
      if (!validRefPath(path)) return { ok: false, error: '仅可引用项目内的普通文件。' };
      const start = tag.start ?? 0;
      const end = tag.end ?? 0;
      if (start < 1 || end < start) return { ok: false, error: '请选择有效行号。' };
      const token = selectionToken(path, start, end);
      if (!selectionIncluded(body, token)) body = appendToken(body, token);
      const content = read(path);
      if (content === undefined) return { ok: false, error: `找不到引用的文件：${path}` };
      const lines = content.split(/\r?\n/);
      if (end > lines.length) return { ok: false, error: '请选择有效行号。' };
      const slice = lines.slice(start - 1, end).join('\n');
      if (/[\u0000-\u0008\u000b\u000c\u000e-\u001f]/.test(slice)) {
        return { ok: false, error: '选区包含无法安全显示的控制字符。' };
      }
      const bytes = Buffer.byteLength(slice, 'utf8');
      if (bytes > MAX_SELECTION) return { ok: false, error: '每次最多引用 32 KiB，请缩小选区。' };
      total += bytes;
      if (total > MAX_SELECTION) return { ok: false, error: '本条消息最多附带 32 KiB 代码。' };
      blocks.push(`\n\n--- ${token} ---\n${slice}\n--- 引用结束 ---`);
      continue;
    }
    if (tag.path !== undefined && !validRefPath(tag.path)) {
      return { ok: false, error: '仅可引用项目内的普通文件。' };
    }
    const token = tagToken(tag);
    if (token && !selectionIncluded(body, token)) body = appendToken(body, token);
  }
  return { ok: true, text: body + blocks.join(''), attachments };
}

function appendToken(text: string, token: string): string {
  if (!text.trim()) return token;
  return text.replace(/\s+$/, '') + '\n' + token;
}
