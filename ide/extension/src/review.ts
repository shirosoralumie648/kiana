import { isAbsolute, relative, resolve, sep } from 'node:path';
import type { Host } from './host';

export type Hunk = {
  hunk_id: string;
  new_start: number;
  new_lines: number;
  old_lines: number;
  old_start: number;
  patch: string;
};
type File = {
  path: string;
  status: 'added' | 'deleted' | 'modified' | 'source_control_only';
  kind: 'text' | 'binary' | 'large' | 'unsupported';
  etag: string | null;
  restorable: boolean;
  preexisting: boolean;
  paired_path?: string;
};
type Result = { files: File[]; preexisting: Record<string, string>; incomplete: boolean; git: boolean };
type Preview = {
  before: string | null;
  after: string | null;
  beforeHex?: string | null;
  afterHex?: string | null;
  hunks: Hunk[];
};
export type Change = File & {
  turn: string;
  source: 'agent' | 'unknown';
  canStage: boolean;
  dirtyAtStart: boolean;
  combinedFrom?: string;
  turnCount?: number;
  preview?: Preview;
  acceptedHunks?: Set<string>;
  disposition?: 'accept' | 'revert';
};
type Turn = { id: string; changes: Map<string, Change>; preexisting: Record<string, string> };
export type Baseline = { turn: string; exclusions: Set<string>; seq: number; session: string };
type Undo = { id: string; view: Change };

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

export class Review {
  readonly turns: Turn[] = [];
  private visible = new Map<string, Change>();
  private activeTurn: string | undefined;
  private undoItem: Undo | undefined;
  private changing = false;
  private readonly feedback = new Map<string, string>();
  constructor(
    private host: Host,
    private dirty: (path: string) => boolean,
  ) {}

  get changes() {
    return this.visible;
  }
  get canUndo() {
    return !!this.undoItem;
  }
  get selectedTurn() {
    return this.activeTurn ?? '';
  }
  get preexisting() {
    return (
      this.turns.find((turn) => turn.id === this.activeTurn)?.preexisting ??
      this.turns.at(-1)?.preexisting ??
      {}
    );
  }
  get feedbackCount() {
    return this.feedback.size;
  }

  async baseline(session: string): Promise<Baseline> {
    const seq = await this.host.writes().then(
      (writes) => writes.seq,
      () => 0,
    );
    const start = await this.host.project<{ turn: string }>('review/start', {});
    return { turn: start.turn, session, exclusions: new Set(), seq };
  }

  async collect(start: Baseline) {
    const [result, edits] = await Promise.all([
      this.host.project<Result>('review/finish', { turn: start.turn }),
      this.host.writes(start.seq).then(
        (writes) => writes.edits,
        () => new Map<string, string>(),
      ),
    ]);
    const changes = new Map<string, Change>();
    for (const file of result.files) {
      const confirmed = file.etag && edits.get(file.path) === file.etag;
      changes.set(file.path, {
        ...file,
        canStage: result.git && confirmed === true && !file.preexisting,
        turn: start.turn,
        dirtyAtStart: start.exclusions.has(file.path),
        source: confirmed ? 'agent' : 'unknown',
      });
    }
    if (this.turns.length >= 5) this.turns.shift();
    this.turns.push({ id: start.turn, changes, preexisting: result.preexisting });
    this.select(start.turn);
    return { open: changes.keys().next().value, skipped: result.incomplete ? 1 : 0 };
  }

  select(turn: string) {
    if (turn && !this.turns.some((item) => item.id === turn)) return;
    this.activeTurn = turn || undefined;
    if (turn) {
      this.visible = new Map(this.turns.find((item) => item.id === turn)?.changes ?? []);
      return;
    }
    this.visible = new Map();
    for (const item of this.turns) {
      for (const change of item.changes.values()) {
        const earlier = this.visible.get(change.path);
        const first = earlier?.combinedFrom ?? earlier?.turn;
        this.visible.set(
          change.path,
          first
            ? {
                ...change,
                restorable: false,
                combinedFrom: first,
                turnCount: (earlier?.turnCount ?? 1) + 1,
              }
            : change,
        );
      }
    }
  }

  async preview(change: Change) {
    if (change.combinedFrom) {
      const [first, latest] = await Promise.all([
        this.host.project<Preview>('review/file', { turn: change.combinedFrom, path: change.path }),
        this.host.project<Preview>('review/file', { turn: change.turn, path: change.path }),
      ]);
      return { ...latest, before: first.before, beforeHex: first.beforeHex ?? null, hunks: [] };
    }
    change.preview ??= await this.host.project<Preview>('review/file', {
      turn: change.turn,
      path: change.path,
    });
    return change.preview;
  }

  blocked(path: string) {
    return this.dirty(path);
  }
  async act(path: string, id: string, action: 'accept' | 'revert', stage = false) {
    const item = this.visible.get(path);
    if (this.changing || !item || item.disposition || item.combinedFrom) throw Error('stale');
    this.changing = true;
    try {
      const isHunk = id !== 'file';
      if (isHunk && !(await this.preview(item)).hunks.some((h) => h.hunk_id === id)) throw Error('stale');
      if (action === 'accept') {
        if (isHunk) {
          item.acceptedHunks ??= new Set();
          item.acceptedHunks.add(id);
          if (item.preview?.hunks.some((h) => !item.acceptedHunks?.has(h.hunk_id))) return;
        } else if (stage) {
          if (item.dirtyAtStart || this.dirty(path) || item.source === 'unknown') throw Error('stale');
          await this.host.project('review/restore', { turn: item.turn, path, action: 'stage' });
        }
      } else {
        if (!item.restorable || item.dirtyAtStart || this.dirty(path)) throw Error('stale');
        if (isHunk && item.acceptedHunks?.has(id)) throw Error('stale');
        if (!isHunk && item.acceptedHunks?.size) throw Error('stale');
        const result = await this.host.project<{ undo: string; remaining?: Preview }>('review/restore', {
          turn: item.turn,
          path,
          action: 'revert',
          ...(isHunk ? { hunk: id } : {}),
        });
        this.undoItem = { id: result.undo, view: item };
        if (result.remaining) {
          item.preview = result.remaining;
          if (result.remaining.hunks.some((h) => !item.acceptedHunks?.has(h.hunk_id))) return;
        }
      }
      item.disposition = action;
      this.select(this.selectedTurn);
    } finally {
      this.changing = false;
    }
  }

  async undo() {
    const item = this.undoItem;
    if (this.changing || !item || this.dirty(item.view.path)) throw Error('stale');
    this.changing = true;
    try {
      await this.host.project('review/restore', { action: 'undo', undo: item.id });
      this.undoItem = undefined;
      delete item.view.disposition;
      delete item.view.preview;
      this.select(item.view.turn);
      return item.view.path;
    } finally {
      this.changing = false;
    }
  }

  comment(path: string, line: number | undefined, text: string) {
    const change = this.visible.get(path);
    if (!change || !text.trim()) return;
    this.feedback.set(
      JSON.stringify([change.turn, path, line ?? null]),
      path + (line ? ':' + line : '') + '\n' + text.trim(),
    );
  }

  feedbackText() {
    if (!this.feedback.size) return '';
    return (
      '请处理这批文件审查意见。先核对当前文件，再修改相关部分。\n\n' +
      [...this.feedback.values()].join('\n\n')
    );
  }
  clearFeedback() {
    this.feedback.clear();
  }
}
