// Only a successful tool in this turn, a matching workspace write digest
// and a previously clean path can become a one-click review. User edits are
// left in Source Control, even when they are in another hunk of the file.
import { createHash } from 'node:crypto';
import { isAbsolute, relative, resolve, sep } from 'node:path';
import type { Entry, Host } from './host';

export type Hunk = {
  hunk_id: string;
  new_start: number;
  new_lines: number;
  old_lines: number;
  old_start: number;
  patch: string;
};
type Diff = { path: string; status: string; hunks: Hunk[] };
type Disk = { content: string; etag: string; encoding: string; truncated: boolean };
export type Change = Diff & { before: string; after: string; etag: string };
export type Baseline = { exclusions: Set<string>; seq: number; session: string };
type Status = { changelists: { files: { path: string }[] }[] };
type Undo = { id: string; path: string; view: Change };

export function changedLine(h: Hunk) {
  let line = h.new_start;
  for (const row of h.patch.split('\n').slice(1)) {
    if (!row.startsWith(' ')) break;
    line++;
  }
  return Math.max(1, line);
}

export function projectPath(root: string, path: string) {
  if (!path || /[\x00-\x1f\x7f]/.test(path)) return undefined;
  const key = relative(root, resolve(root, path)).split(sep).join('/');
  return !key || key === '..' || key.startsWith('../') || isAbsolute(key) ? undefined : key;
}

// Rebuild the index side from the exact displayed hunks. Never run Git
// from the extension, shell out with model text or write an editor buffer.
export function reverse(content: string, hunks: Hunk[]): string {
  const lines = content.match(/[^\n]*\n|[^\n]+$/g) ?? [];
  for (const hunk of [...hunks].reverse()) {
    const old: string[] = [],
      next: string[] = [];
    const rows = hunk.patch.match(/[^\n]*\n|[^\n]+$/g) ?? [];
    for (let i = 1; i < rows.length; i++) {
      const op = rows[i][0];
      if (op === '\\') continue;
      if (![' ', '-', '+'].includes(op)) throw Error('patch');
      const raw = rows[i].slice(1);
      const line = rows[i + 1]?.startsWith('\\') ? raw.replace(/\n$/, '') : raw;
      if (op !== '+') old.push(line);
      if (op !== '-') next.push(line);
    }
    const start = hunk.new_start - (hunk.new_lines > 0 ? 1 : 0);
    if (
      start < 0 ||
      start > lines.length ||
      old.length !== hunk.old_lines ||
      next.length !== hunk.new_lines ||
      next.some((line, n) => line !== lines[start + n])
    )
      throw Error('stale');
    lines.splice(start, next.length, ...old);
  }
  return lines.join('');
}

export function successfulWrites(root: string, history: Entry[]): Set<string> {
  const paths = new Set<string>();
  const calls = new Map<string, string>();
  for (const { message } of history) {
    if (message.role === 'user') {
      paths.clear();
      calls.clear();
    }
    if (message.role === 'assistant' && Array.isArray(message.content)) {
      for (const part of message.content) {
        if (part.type !== 'toolCall' || !part.id || !['write', 'edit'].includes(part.name ?? '')) continue;
        const path = projectPath(root, part.arguments?.path ?? '');
        if (path) calls.set(part.id, path);
      }
    }
    if (message.role === 'toolResult' && message.isError === false) {
      const path = calls.get(message.toolCallId ?? '');
      if (path) paths.add(path);
    }
  }
  return paths;
}

export const digest = (data: string) => 'sha256:' + createHash('sha256').update(data).digest('hex');

export class Review {
  readonly changes = new Map<string, Change>();
  private undoItem: Undo | undefined;
  private changing = false;
  constructor(
    private host: Host,
    private dirty: (path: string) => boolean,
  ) {}
  get canUndo() {
    return !!this.undoItem;
  }
  private diff = async () => {
    const tree = await this.host.project<{ groups: { files: Diff[] }[] }>('git/diff?group=tree');
    return tree.groups.flatMap((g) => g.files);
  };
  private file = (path: string) => this.host.project<Disk>('file?path=' + encodeURIComponent(path));

  async baseline(session: string): Promise<Baseline> {
    const status = await this.host.project<Status>('git/status');
    const exclusions = new Set(status.changelists.flatMap((c) => c.files.map((f) => f.path)));
    const seq = (await this.host.writes()).seq;
    return { session, exclusions, seq };
  }

  async collect(start: Baseline, history: Entry[]): Promise<{ open: string | undefined; skipped: number }> {
    const paths = successfulWrites(this.host.root, history);
    if (!paths.size) return { open: undefined, skipped: 0 };
    const edits = (await this.host.writes(start.seq)).edits;
    const diffs = await this.diff();
    let open: string | undefined,
      reviewed = 0;
    for (const path of paths) {
      this.changes.delete(path);
      if (start.exclusions.has(path) || this.dirty(path) || !edits.has(path)) continue;
      const diff = diffs.find((d) => d.path === path);
      if (!diff?.hunks.length || !['modified', 'untracked', 'added'].includes(diff.status)) continue;
      try {
        const disk = await this.file(path);
        if (
          disk.truncated ||
          disk.encoding !== 'utf-8' ||
          disk.etag !== edits.get(path) ||
          digest(disk.content) !== disk.etag
        )
          continue;
        this.changes.set(path, {
          ...diff,
          before: reverse(disk.content, diff.hunks),
          after: disk.content,
          etag: disk.etag,
        });
        open ??= path;
        reviewed++;
      } catch {
        /* Removed, unreadable and binary files stay in Source Control. */
      }
    }
    return { open, skipped: paths.size - reviewed };
  }

  async act(path: string, hunk_id: string, action: 'accept' | 'revert') {
    const item = this.changes.get(path);
    const selected = item?.hunks.find((h) => h.hunk_id === hunk_id);
    if (this.changing || !item || !selected || this.dirty(path)) throw Error('stale');
    this.changing = true;
    try {
      const disk = await this.file(path);
      const diff = (await this.diff()).find((d) => d.path === path);
      if (
        this.dirty(path) ||
        disk.etag !== item.etag ||
        !diff ||
        diff.hunks.map((h) => h.hunk_id).join() !== item.hunks.map((h) => h.hunk_id).join()
      ) {
        this.changes.delete(path);
        throw Error('stale');
      }
      const expected = action === 'revert' ? reverse(disk.content, [selected]) : disk.content;
      const outcome = await this.host.project<{ undo_id: string }>('git/hunk', { path, hunk_id, action });
      this.undoItem = { id: outcome.undo_id, path, view: item };
      this.changes.delete(path);
      if (item.hunks.length < 2) return;
      const remaining = (await this.diff()).find((d) => d.path === path);
      if (!remaining?.hunks.length) return;
      const current = await this.file(path);
      if (current.etag === digest(expected) && !this.dirty(path)) {
        this.changes.set(path, {
          ...remaining,
          before: reverse(expected, remaining.hunks),
          after: expected,
          etag: current.etag,
        });
      }
    } finally {
      this.changing = false;
    }
  }

  async undo() {
    const item = this.undoItem;
    if (this.changing || !item || this.dirty(item.path)) throw Error('stale');
    this.changing = true;
    try {
      await this.host.project('git/undo', { undo_id: item.id });
      this.undoItem = undefined;
      this.changes.delete(item.path);
      if ((await this.file(item.path)).etag === item.view.etag) this.changes.set(item.path, item.view);
      return item.path;
    } finally {
      this.changing = false;
    }
  }
}
