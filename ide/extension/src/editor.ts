import * as vscode from 'vscode';
import { join } from 'node:path';
import { randomUUID } from 'node:crypto';
import { changedLine, projectPath, Review } from './review';
import { Approval, reviewable } from './host';

export class EditorReview implements vscode.TextDocumentContentProvider, vscode.CodeLensProvider {
  private readonly lenses = new vscode.EventEmitter<void>();
  readonly onDidChangeCodeLenses = this.lenses.event;
  private readonly originals = new Map<string, string>();
  constructor(
    private root: string,
    private review: Review,
    readonly scope: string,
  ) {
    this.resources = vscode.Disposable.from(
      vscode.workspace.registerTextDocumentContentProvider(this.scheme, this),
      vscode.languages.registerCodeLensProvider({ scheme: 'file' }, this),
      vscode.workspace.onDidCloseTextDocument((doc) => this.originals.delete(doc.uri.toString())),
      this.lenses,
    );
  }
  private readonly resources: vscode.Disposable;
  get scheme() {
    return 'kiana-before-' + this.scope;
  }
  dispose() {
    this.resources.dispose();
    this.originals.clear();
  }
  changed() {
    this.lenses.fire();
  }
  provideTextDocumentContent(uri: vscode.Uri) {
    return this.originals.get(uri.toString()) ?? '';
  }
  provideCodeLenses(doc: vscode.TextDocument) {
    const path = projectPath(this.root, doc.fileName);
    const change = path ? this.review.changes.get(path) : undefined;
    // Never place an action over an unsaved or externally updated version.
    if (!path || !change || doc.isDirty || doc.getText() !== change.after) return [];
    return change.hunks.flatMap((h, index) => {
      const start = Math.min(change.after.split('\n').length - 1, changedLine(h) - 1);
      const range = doc.lineAt(Math.min(start, doc.lineCount - 1)).range;
      return [
        ['accept', '✓ 接受并暂存'],
        ['revert', '× 拒绝并还原'],
      ].map(
        ([action, title]) =>
          new vscode.CodeLens(range, {
            title: title + ' · ' + (index + 1) + '/' + change.hunks.length,
            command: 'kiana.hunk',
            arguments: [this.scope, path, h.hunk_id, action],
          }),
      );
    });
  }
  async open(path: string) {
    const change = this.review.changes.get(path);
    if (!change) return;
    const real = vscode.Uri.file(join(this.root, path));
    const original = real.with({ scheme: this.scheme, query: randomUUID() });
    this.originals.set(original.toString(), change.before);
    await vscode.commands.executeCommand('vscode.diff', original, real, 'Kiana · ' + path, {
      preview: true,
      preserveFocus: false,
      viewColumn: vscode.ViewColumn.One,
    });
  }
}

export class Activity implements vscode.TreeDataProvider<vscode.TreeItem> {
  private items: vscode.TreeItem[] = [];
  private readonly changed = new vscode.EventEmitter<void>();
  readonly onDidChangeTreeData = this.changed.event;
  getTreeItem(row: vscode.TreeItem) {
    return row;
  }
  getChildren() {
    return this.items;
  }
  render(rows: { icon: string; label: string; detail: string; tooltip?: string }[]) {
    this.items = rows.map((row) => {
      const item = new vscode.TreeItem(row.label);
      item.iconPath = new vscode.ThemeIcon(row.icon);
      item.description = row.detail;
      if (row.tooltip) item.tooltip = row.tooltip;
      item.command = { title: '打开 Kiana', command: 'kiana.focus' };
      return item;
    });
    this.changed.fire();
  }
  dispose() {
    this.changed.dispose();
  }
}

export function displayArgs(item: Approval) {
  if (item.payload.truncated || !item.args) return '参数已隐藏或过长，无法放行。';
  const value = item.args as Record<string, unknown>;
  return Object.keys(value).length === 1 &&
    typeof value.arguments_json === 'string' &&
    item.affected_resources.some((r) => r.includes('"edit_preview_json":true'))
    ? value.arguments_json
    : JSON.stringify(value, null, 2);
}

function plain(value: string) {
  return value
    .replace(/[\x00-\x09\x0b-\x1f\x7f-\x9f\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/g, '')
    .replaceAll('\n', '\r\n');
}

// An integrated terminal bound to the exact approval ID and version that
// the user saw. No shell, bearer on disk, or second Host session is needed.
export class ApprovalTerminal implements vscode.Pseudoterminal {
  private out = new vscode.EventEmitter<string>();
  readonly onDidWrite = this.out.event;
  private current: Approval | undefined;
  private opened = false;
  private submitting = false;
  private last = '';
  constructor(
    private cards: () => Approval[],
    private decide: (a: Approval, allow: boolean) => Promise<boolean>,
  ) {}
  open() {
    this.opened = true;
    this.out.fire('Kiana   /   项目审批\r\n同一项审批以最先提交的有效决定为准。\r\n');
    this.refresh();
  }
  close() {
    this.opened = false;
    this.out.dispose();
  }
  refresh() {
    if (!this.opened || this.submitting) return;
    const item = this.cards()[0];
    const key = item ? item.approval_id + '-' + item.decision_seq : 'none';
    if (key === this.last) {
      this.current = item;
      return;
    }
    if (this.current) this.out.fire('\r\n该请求已在其他端处理或过期。\r\n');
    this.current = item;
    this.last = key;
    if (!item) {
      this.out.fire('\r\n等待新的审批…\r\n');
      return;
    }
    const msg = [item.approval_id, '风险 ' + item.risk, ...item.affected_resources, displayArgs(item)].join(
      '\n',
    );
    this.out.fire(
      '\r\n' + plain(msg) + '\r\n' + (reviewable(item) ? '[Y] 允许一次   ' : '') + '[N] 拒绝\r\n',
    );
  }
  handleInput(input: string) {
    const card = this.current;
    if (!card || this.submitting || !/^[yYnN]$/.test(input)) return;
    const allow = input.toLowerCase() === 'y';
    if (allow && !reviewable(card)) return;
    this.submitting = true;
    void this.decide(card, allow)
      .then((ok) => {
        this.out.fire(ok ? (allow ? '已允许一次\r\n' : '已拒绝\r\n') : '未提交，请核对最新状态。\r\n');
      })
      .finally(() => {
        this.current = undefined;
        this.last = '';
        this.submitting = false;
        this.refresh();
      });
  }
}
