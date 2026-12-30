import * as vscode from 'vscode';
import { readFileSync, realpathSync } from 'node:fs';
import { join } from 'node:path';
import { randomBytes } from 'node:crypto';
import { Activity } from './editor';
import { Project } from './project';
import { focusWorkTicket } from './work_ticket_focus';
import { openRules, saveRuleFromConversation } from './rules';
import { importSettings } from './import_settings';

const command = vscode.commands.executeCommand;
const focus = () => command('kiana.chat.focus');
const gettingStarted = () =>
  command('workbench.action.openWalkthrough', 'kiana.kiana#gettingStarted', false);
let panel: Panel | undefined;

export function activate(context: vscode.ExtensionContext) {
  panel = new Panel(context);
  panel.register();
}
export async function deactivate() {
  await panel?.close();
  panel = undefined;
}

// One webview, one controller per canonical local folder. The opaque
// scope also fences delayed posts from an old selection or a removed root.
export class Panel implements vscode.WebviewViewProvider {
  view: vscode.WebviewView | undefined;
  readyView: vscode.WebviewView | undefined;
  readonly activity = new Activity();
  current!: Project;
  selectionRevision = 0;
  private roots = new Map<string, Project>();
  private media: vscode.Uri;
  constructor(readonly context: vscode.ExtensionContext) {
    this.media = vscode.Uri.joinPath(context.extensionUri, 'media');
  }

  register() {
    const register = (id: string, execute: (project: Project, ...args: unknown[]) => unknown) =>
      vscode.commands.registerCommand('kiana.' + id, (...args) => {
        const project = this.current;
        return project.safe(() => execute(project, ...args));
      });
    this.context.subscriptions.push(
      this.activity,
      vscode.window.registerTreeDataProvider('kiana.activity', this.activity),
      vscode.window.registerWebviewViewProvider('kiana.chat', this, {
        webviewOptions: { retainContextWhenHidden: true },
      }),
      register('focus', focus),
      register('gettingStarted', gettingStarted),
      register('importSettings', importSettings),
      register('newConversation', (p) => p.newConversation()),
      register('activityView', () => command('kiana.activity.focus')),
      register('refresh', (p) => p.reconnect()),
      register('gitStatus', (p) => p.gitStatus()),
      register('approvals', (p) => p.openApprovals()),
      register('settings', async () => {
        await focus();
        await this.view?.webview.postMessage({ action: 'settings' });
      }),
      register('agentTerminal', (p) => p.newTerminal(false)),
      register('projectEnvironment', (p) => p.environmentMenu()),
      register('rules', (p) => openRules(p)),
      register('saveRule', (p) => saveRuleFromConversation(p)),
      register('workTerminal', (p) => p.newTerminal(true)),
      register('workDesk', async (p, scope, selection, epoch) => {
        if (!(await p.openWorkDesk(scope, selection, epoch, focus))) {
          p.render();
          await vscode.window.showInformationMessage('请先核对当前项目和管家，再从“进行中”打开。');
        }
      }),
      register('workTicket', async (p, id, scope, selection, epoch) => {
        if (typeof id !== 'string') return;
        const current = () => (p.isCurrentWorkRow(scope, selection, epoch) ? p : undefined);
        if (!current() || !(await focusWorkTicket(p, current, id, focus, () => p.verifyWorkTarget(epoch))))
          await vscode.window.showInformationMessage('项目或管家已切换，请从当前工单列表重新打开。');
      }),
      register('hunk', (p, scope, ...args) => {
        if (p.scope === scope) return p.hunk(...args);
        return vscode.window.showInformationMessage(
          '请先在 Kiana 中切换到这个文件所属的项目，再审查改动。',
        );
      }),
      register('undo', (p) => p.undo()),
      register('reviewMenu', (p) => p.reviewMenu()),
      register('reviewNext', (p) => p.reviewAction('next')),
      register('reviewPrevious', (p) => p.reviewAction('previous')),
      register('reviewAccept', (p) => p.reviewAction('accept')),
      register('reviewReject', (p) => p.reviewAction('revert')),
      register('reviewAcceptAll', (p) => p.reviewAction('acceptAll')),
      register('reviewRejectAll', (p) => p.reviewAction('revertAll')),
      register('reviewComment', (p) => p.reviewAction('comment')),
      register('reviewFeedback', (p) => p.reviewAction('feedback')),
      register('reviewCheckpoint', (p) => p.returnToCheckpoint()),
      register('reviewUndoCheckpoint', (p) => p.undoCheckpoint()),
      register('addSelection', (p) => p.addSelection()),

      vscode.workspace.onDidGrantWorkspaceTrust(() => this.sync()),
      vscode.workspace.onDidChangeWorkspaceFolders(() => this.sync()),
    );
    this.sync();
    const focused = this.context.workspaceState.get('visited')
      ? Promise.resolve()
      : Promise.resolve(focus())
          .then(() => this.context.workspaceState.update('visited', true))
          .catch(() => undefined);
    if (!this.context.globalState.get('gettingStartedShown')) {
      void focused.then(gettingStarted).then(
        () => this.context.globalState.update('gettingStartedShown', true),
        () => undefined,
      );
    }
  }

  private sync() {
    const next = new Map<string, Project>();
    for (const folder of vscode.workspace.workspaceFolders ?? []) {
      if (folder.uri.scheme !== 'file' || vscode.env.remoteName) continue;
      let root: string;
      try {
        root = realpathSync.native(folder.uri.fsPath);
      } catch {
        continue;
      }
      const key = process.platform === 'win32' ? root.toLowerCase() : root;
      if (next.has(key)) continue;
      const item = this.roots.get(key) ?? new Project(this, root, folder.name);
      item.name = folder.name;
      next.set(key, item);
    }
    if (!next.size) next.set('', this.roots.get('') ?? new Project(this, '', ''));
    for (const [key, item] of this.roots) if (!next.has(key)) void item.close();
    this.roots = next;
    this.select(
      this.items().find((p) => p === this.current) ??
        this.items().find((p) => p.storageKey === this.context.workspaceState.get('selectedProject')) ??
        this.items()[0],
    );
  }

  private items() {
    return [...this.roots.values()];
  }
  get projects() {
    const rows = this.items();
    return rows.map((p) => ({
      scope: p.scope,
      name: rows.filter((other) => other.name === p.name).length > 1 ? p.root : p.name,
      pending: p.pendingCount,
    }));
  }
  updateProjects() {
    void this.view?.webview.postMessage({
      action: 'projects',
      scope: this.current.scope,
      projects: this.projects,
    });
  }
  private select(project: Project) {
    const previous = this.current;
    this.current = project;
    if (project !== previous) {
      this.selectionRevision += 1;
      previous?.visible(false);
    }
    if (project.root) void this.context.workspaceState.update('selectedProject', project.storageKey);
    project.render();
    void project.safe(async () => {
      await project.connect();
      if (project === this.current) project.visible(!!this.view?.visible);
    });
  }

  private receive(input: unknown) {
    if (!input || typeof input !== 'object') return;
    const m = input as Record<string, unknown>;
    const project = this.current;
    if (m.action === 'ready') return project.webviewReady();
    if (m.scope !== project.scope) {
      // A late queue submission has already cleared the old project's composer.
      if (m.action === 'queue') {
        const origin = this.items().find((p) => p.scope === m.scope);
        if (origin) void origin.safe(() => origin.receive(m));
      }
      return;
    }
    if (m.action === 'selectProject') {
      const next = this.items().find((p) => p.scope === m.value);
      if (next) this.select(next);
      return;
    }
    void project.safe(() => project.receive(m));
  }

  resolveWebviewView(view: vscode.WebviewView) {
    this.view = view;
    this.current.visible(view.visible);
    const web = view.webview;
    web.options = { enableScripts: true, localResourceRoots: [this.media] };
    const base = web.asWebviewUri(this.media).toString();
    const nonce = randomBytes(18).toString('hex');
    web.html = readFileSync(join(this.media.fsPath, 'index.html'), 'utf8')
      .replaceAll('$CSP', web.cspSource)
      .replaceAll('$NONCE', nonce)
      .replaceAll('$MEDIA', base);
    web.onDidReceiveMessage((m) => {
      if (this.view === view) this.receive(m);
    });
    view.onDidChangeVisibility(() => this.current.visible(view.visible));
    view.onDidDispose(() => {
      if (this.view !== view) return;
      this.view = undefined;
      this.readyView = undefined;
      this.current.visible(false);
    });
  }

  async close() {
    await Promise.all(this.items().map((p) => p.close()));
    this.roots.clear();
  }
}
