import * as vscode from 'vscode';
import { join } from 'node:path';
import { randomUUID } from 'node:crypto';
import { changedLine, projectPath, Review } from './review';
import { Approval, displayArgs, reviewable } from './host';
import { ApprovalKeyGuard } from './approval_keys';

export class EditorReview implements vscode.TextDocumentContentProvider, vscode.CodeLensProvider {
  private readonly lenses = new vscode.EventEmitter<void>();
  readonly onDidChangeCodeLenses = this.lenses.event;
  private readonly status = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 20);
  private readonly originals = new Map<string, string>();
  private readonly changedLines = vscode.window.createTextEditorDecorationType({
    isWholeLine: true,
    backgroundColor: new vscode.ThemeColor('diffEditor.insertedLineBackground'),
    overviewRulerColor: new vscode.ThemeColor('editorOverviewRuler.modifiedForeground'),
    overviewRulerLane: vscode.OverviewRulerLane.Left,
  });
  constructor(
    private root: string,
    private review: () => Review | undefined,
    readonly scope: string,
  ) {
    this.resources = vscode.Disposable.from(
      vscode.workspace.registerTextDocumentContentProvider(this.scheme, this),
      vscode.languages.registerCodeLensProvider({ scheme: 'file' }, this),
      vscode.workspace.onDidCloseTextDocument((doc) => this.originals.delete(doc.uri.toString())),
      this.lenses,
      this.status,
      this.changedLines,
      vscode.window.onDidChangeVisibleTextEditors(() => this.changed()),
      vscode.workspace.onDidChangeTextDocument(() => this.decorate()),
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
    this.repaint();
    for (const editor of vscode.window.visibleTextEditors) {
      const doc = editor.document;
      const path = doc.uri.scheme === 'file' && projectPath(this.root, doc.fileName);
      const review = this.review();
      const item = path && review ? review.changes.get(path) : undefined;
      if (review && item?.kind === 'text' && !item.preview && !item.combinedFrom) {
        void review.preview(item).then(
          () => this.repaint(),
          () => {},
        );
      }
    }
  }
  private repaint() {
    this.lenses.fire();
    this.decorate();
  }
  private decorate() {
    for (const editor of vscode.window.visibleTextEditors) {
      const doc = editor.document;
      const path = doc.uri.scheme === 'file' && projectPath(this.root, doc.fileName);
      const review = this.review();
      const item = path && review ? review.changes.get(path) : undefined;
      const preview = item?.preview;
      const lines =
        !item?.disposition && preview?.after === doc.getText()
          ? preview.hunks
              .filter((h) => !item?.acceptedHunks?.has(h.hunk_id))
              .map((h) => doc.lineAt(Math.min(doc.lineCount, changedLine(h)) - 1).range)
          : [];
      editor.setDecorations(this.changedLines, lines);
    }
  }
  updateStatus(current: string | undefined, enabled: boolean) {
    const review = this.review();
    const pending = review ? [...review.changes.values()].filter((item) => !item.disposition) : [];
    if (!enabled || !pending.length) {
      this.status.hide();
      return;
    }
    const ordinal = Math.max(1, pending.findIndex((item) => item.path === current) + 1);
    this.status.text = '$(diff) 第 ' + ordinal + ' 个文件，共 ' + pending.length + ' 个';
    this.status.name = 'Kiana 改动审查';
    this.status.tooltip = '打开键盘可操作的审查菜单';
    this.status.command = 'kiana.reviewMenu';
    this.status.show();
  }
  provideTextDocumentContent(uri: vscode.Uri) {
    return this.originals.get(uri.toString()) ?? '';
  }
  provideCodeLenses(doc: vscode.TextDocument) {
    const path = projectPath(this.root, doc.fileName);
    const review = this.review();
    const change = path && review ? review.changes.get(path) : undefined;
    if (!path || !change || change.disposition || change.combinedFrom || doc.isDirty) return [];
    const range = doc.lineAt(0).range;
    const actions = (target: vscode.Range, id: string, name: string) =>
      [
        ['accept', '接受'],
        ['revert', '拒绝'],
      ].map(
        ([action, title]) =>
          new vscode.CodeLens(target, {
            title: 'Kiana · ' + title + name,
            command: 'kiana.hunk',
            arguments: [this.scope, path, id, action],
          }),
      );
    const hunks =
      change.status === 'modified' && change.preview?.after === doc.getText()
        ? change.preview.hunks.filter((h) => !change.acceptedHunks?.has(h.hunk_id))
        : [];
    return [
      ...actions(range, 'file', '文件'),
      ...hunks.flatMap((h) =>
        actions(doc.lineAt(Math.min(doc.lineCount, changedLine(h)) - 1).range, h.hunk_id, '此处'),
      ),
    ];
  }
  async open(path: string, preview = false) {
    const review = this.review();
    if (!review) return;
    const change = review.changes.get(path);
    if (!change) return;
    if (change.kind === 'unsupported') {
      void vscode.window.showInformationMessage('此路径不是普通文件。请通过项目文件管理器查看。');
      return;
    }
    const real = vscode.Uri.file(join(this.root, path));
    if (change.status !== 'deleted' && change.kind === 'text' && !preview) {
      await vscode.commands.executeCommand('vscode.open', real);
      if (change.kind === 'text') {
        await review.preview(change);
        this.changed();
      }
      return;
    }
    const data = await review.preview(change);
    const original = real.with({ scheme: this.scheme, query: randomUUID() });
    this.originals.set(original.toString(), data.before ?? data.beforeHex ?? '此历史文件超出预览范围。');
    if (change.status === 'deleted') {
      await vscode.commands.executeCommand('vscode.open', original);
      return;
    }
    const after = original.with({ query: randomUUID() });
    this.originals.set(after.toString(), data.after ?? data.afterHex ?? '此文件超出预览范围。');
    if (!preview || (data.after === null && !data.afterHex)) {
      await vscode.commands.executeCommand('vscode.open', after);
      return;
    }
    await vscode.commands.executeCommand('vscode.diff', original, after, 'Kiana · ' + path, {
      preview: true,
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
  render(
    rows: {
      icon: string;
      label: string;
      detail: string;
      tooltip?: string;
      command?: { title: string; command: string; arguments?: unknown[] };
    }[],
  ) {
    this.items = rows.map((row) => {
      const item = new vscode.TreeItem(row.label);
      item.iconPath = new vscode.ThemeIcon(row.icon);
      item.description = row.detail;
      if (row.tooltip) item.tooltip = row.tooltip;
      item.command = row.command ?? { title: '打开 Kiana', command: 'kiana.focus' };
      return item;
    });
    this.changed.fire();
  }
  dispose() {
    this.changed.dispose();
  }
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
  private plan: string | undefined;
  private opened = false;
  private submitting = false;
  private last = '';
  private guard = new ApprovalKeyGuard();
  constructor(
    private cards: () => Approval[],
    private decide: (a: Approval, allow: boolean) => Promise<boolean>,
    private planId: () => string | undefined,
    private decidePlan: (id: string, accept: boolean) => Promise<boolean>,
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
    const plan = !item ? this.planId() : undefined;
    const key = item ? item.approval_id + '-' + item.decision_seq : (plan ?? 'none');
    if (key === this.last) {
      this.current = item;
      return;
    }
    if (this.current || this.plan) this.out.fire('\r\n该请求已在其他端处理或过期。\r\n');
    this.current = item;
    this.last = key;
    this.plan = plan;
    this.guard.show(Date.now());
    if (plan) {
      this.out.fire(
        '\r\n计划等待批准，可在面板查看计划文档。\r\n[Y] 批准并开始（按 Enter 确认）   [N] 继续修改\r\n',
      );
      return;
    }
    if (!item) {
      this.out.fire('\r\n等待新的审批…\r\n');
      return;
    }
    const msg = [item.approval_id, '风险 ' + item.risk, ...item.affected_resources, displayArgs(item)].join(
      '\n',
    );
    this.out.fire(
      '\r\n' +
        plain(msg) +
        '\r\n' +
        (reviewable(item) ? '[Y] 允许一次（按 Enter 确认）   ' : '') +
        '[N] 拒绝\r\n',
    );
  }
  handleInput(input: string) {
    const card = this.current;
    const plan = this.plan;
    if ((!card && !plan) || this.submitting) return;
    const action = this.guard.input(input, Date.now(), !card || reviewable(card));
    if (action === 'ignore') return;
    if (action === 'arm') {
      this.out.fire('\r\n已选中允许，按 Enter 确认，按 N 拒绝。\r\n');
      return;
    }
    const allow = action === 'allow';
    this.submitting = true;
    void (card ? this.decide(card, allow) : this.decidePlan(plan!, allow))
      .then((ok) => {
        this.out.fire(
          ok ? (card && allow ? '已允许一次\r\n' : '已提交决定\r\n') : '未提交，请核对最新状态。\r\n',
        );
      })
      .finally(() => {
        this.current = undefined;
        this.last = '';
        this.submitting = false;
        this.refresh();
      });
  }
}
