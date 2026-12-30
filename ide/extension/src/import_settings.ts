import * as vscode from 'vscode';

const limit = 256 * 1024;
type Value = string | number | boolean;
const allowed: Record<string, (value: unknown) => value is Value> = {
  'workbench.colorTheme': (v): v is string =>
    typeof v === 'string' && v.length > 0 && v.length <= 100 && !/[\x00-\x1f\x7f]/.test(v),
  'editor.fontSize': (v): v is number => typeof v === 'number' && Number.isFinite(v) && v >= 6 && v <= 100,
  'editor.tabSize': (v): v is number => Number.isInteger(v) && (v as number) >= 1 && (v as number) <= 16,
  'editor.insertSpaces': (v): v is boolean => typeof v === 'boolean',
  'editor.minimap.enabled': (v): v is boolean => typeof v === 'boolean',
  'editor.wordWrap': (v): v is string =>
    typeof v === 'string' && ['off', 'on', 'wordWrapColumn', 'bounded'].includes(v),
};

// Strip JSONC comments and trailing commas without touching quoted strings.
export function parsePreferences(source: string): { entries: [string, Value][]; skipped: number } {
  let clean = '';
  let quoted = false;
  let escaped = false;
  for (let i = 0; i < source.length; i++) {
    const ch = source[i];
    if (quoted) {
      clean += ch;
      if (escaped) escaped = false;
      else if (ch === '\\') escaped = true;
      else if (ch === '"') quoted = false;
    } else if (ch === '"') {
      quoted = true;
      clean += ch;
    } else if (ch === '/' && source[i + 1] === '/') {
      while (i < source.length && source[i] !== '\n' && source[i] !== '\r') i++;
      clean += '\n';
    } else if (ch === '/' && source[i + 1] === '*') {
      const end = source.indexOf('*/', i + 2);
      if (end < 0) throw new Error('invalid comment');
      clean += ' ';
      i = end + 1;
    } else clean += ch;
  }
  let json = '';
  quoted = false;
  escaped = false;
  for (let i = 0; i < clean.length; i++) {
    const ch = clean[i];
    if (quoted) {
      json += ch;
      if (escaped) escaped = false;
      else if (ch === '\\') escaped = true;
      else if (ch === '"') quoted = false;
    } else if (ch === '"') {
      quoted = true;
      json += ch;
    } else if (ch === ',' && /^[\s]*[}\]]/.test(clean.slice(i + 1))) {
      continue;
    } else json += ch;
  }
  const value: unknown = JSON.parse(json);
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error('expected object');
  const rows = Object.entries(value);
  const entries: [string, Value][] = [];
  for (const [key, item] of rows) {
    if (Object.hasOwn(allowed, key) && allowed[key](item)) entries.push([key, item]);
  }
  return { entries, skipped: rows.length - entries.length };
}

export function previewValue(value: Value): string {
  return JSON.stringify(value).replace(
    /[\p{Cc}\p{Cf}\u2028\u2029]/gu,
    (ch) => `\\u{${ch.codePointAt(0)!.toString(16)}}`,
  );
}

export async function importSettings(): Promise<void> {
  const files = await vscode.window.showOpenDialog({
    canSelectMany: false,
    canSelectFiles: true,
    canSelectFolders: false,
    openLabel: '选择设置文件',
    filters: { 'JSON 设置': ['json', 'jsonc'] },
  });
  if (!files?.[0]) return;
  let preview: ReturnType<typeof parsePreferences>;
  try {
    const stat = await vscode.workspace.fs.stat(files[0]);
    if (stat.size > limit) throw new Error('too large');
    const data = await vscode.workspace.fs.readFile(files[0]);
    if (data.byteLength > limit) throw new Error('too large');
    preview = parsePreferences(
      new TextDecoder('utf-8', { fatal: true }).decode(data).replace(/^\uFEFF/, ''),
    );
  } catch {
    await vscode.window.showErrorMessage(
      '无法读取设置文件：请确认文件不超过 256 KiB 且为有效 JSON 或 JSONC。',
    );
    return;
  }
  if (!preview.entries.length) {
    await vscode.window.showInformationMessage('没有可导入的偏好；其他设置均已跳过。');
    return;
  }
  const detail = preview.entries.map(([key, value]) => `${key}: ${previewValue(value)}`).join('\n');
  const choice = await vscode.window.showInformationMessage(
    `将把以下 ${preview.entries.length} 项写入 Kiana IDE 用户设置，跳过 ${preview.skipped} 项。`,
    { modal: true, detail },
    '确认导入',
  );
  if (choice !== '确认导入') return;
  const config = vscode.workspace.getConfiguration();
  let count = 0;
  try {
    for (const [key, value] of preview.entries) {
      await config.update(key, value, vscode.ConfigurationTarget.Global);
      count++;
    }
  } catch {
    await vscode.window.showErrorMessage(
      `导入中断：已保存 ${count} 项，其余未保存。请检查 IDE 设置后重试。`,
    );
    return;
  }
  await vscode.window.showInformationMessage(`已导入 ${count} 项偏好，跳过 ${preview.skipped} 项。`);
}
