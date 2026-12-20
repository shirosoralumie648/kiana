import * as vscode from 'vscode';
import { readFileSync, realpathSync } from 'node:fs';
import { join } from 'node:path';
import { randomBytes } from 'node:crypto';
import { Host, HostError, asMessage, reviewable } from './host';
import type { Active, Approval, Cursor, Frame, Message, Snapshot, Settings } from './host';
import { Review, changedLine, projectPath } from './review';
import type { Baseline } from './review';
import { EditorReview, Activity, ApprovalTerminal, displayArgs } from './editor';
import { Work } from './work';

const command = vscode.commands.executeCommand;
const isText = (value: unknown): value is string => typeof value === 'string';
const focus = () => command('kiana.chat.focus');
let panel: Panel | undefined;

export function activate(context: vscode.ExtensionContext) {
  panel = new Panel(context);
  panel.register();
}
export async function deactivate() {
  await panel?.close();
  panel = undefined;
}

class Panel implements vscode.WebviewViewProvider {
  private view: vscode.WebviewView | undefined;
  private host: Host | undefined;
  private snapshot: Snapshot | undefined;
  private review: Review | undefined;
  private editor: EditorReview | undefined;
  private terminal: ApprovalTerminal | undefined;
  private approvals: Approval[] = [];
  private work: Work | undefined;
  private activity = new Activity();
  private active: Active | undefined;
  private settings: Settings | undefined;
  private messages: Message[] = [];
  private pending: Baseline | undefined;
  private timer: NodeJS.Timeout | undefined;
  private cursor: Cursor | undefined;
  private busy = false;
  private refreshing = false;
  private requested = false;
  private submitting = false;
  private disposed = false;
  private partial = '';
  private paint: NodeJS.Timeout | undefined;
  private error = '';
  private status = '正在连接 Host';
  private tool = '';
  private mode: 'agent' | 'work' = 'agent';
  private media: vscode.Uri;
  constructor(private context: vscode.ExtensionContext) {
    this.media = vscode.Uri.joinPath(context.extensionUri, 'media');
    this.cursor = context.workspaceState.get<Cursor>('foreground');
  }

  register() {
    const register = (id: string, execute: (...args: unknown[]) => unknown) =>
      vscode.commands.registerCommand('kiana.' + id, (...args) => this.safe(() => execute(...args)));
    this.context.subscriptions.push(
      this.activity,
      vscode.window.registerTreeDataProvider('kiana.activity', this.activity),
      vscode.window.registerWebviewViewProvider('kiana.chat', this, {
        webviewOptions: { retainContextWhenHidden: true },
      }),
      register('focus', focus),
      register('activityView', () => command('kiana.activity.focus')),
      register('refresh', () => this.reconnect()),
      register('approvals', () => this.openApprovals()),
      register('settings', async () => {
        await focus();
        await this.view?.webview.postMessage({ action: 'settings' });
      }),
      register('agentTerminal', () => this.newTerminal(false)),
      register('workTerminal', () => this.newTerminal(true)),
      register('hunk', (...args) => this.hunk(...args)),
      register('undo', () => this.undo()),
      vscode.workspace.onDidGrantWorkspaceTrust(() => void this.safe(() => this.connect())),
      vscode.workspace.onDidChangeWorkspaceFolders(() => {
        if (!this.host) void this.safe(() => this.connect());
      }),
    );
    void this.safe(() => this.connect());
    if (!this.context.workspaceState.get('visited')) {
      void focus().then(() => this.context.workspaceState.update('visited', true));
    }
  }

  private async safe(action: () => unknown) {
    try {
      await action();
    } catch (err) {
      this.error = err instanceof HostError ? err.message : '操作未完成，请核对当前项目和 Host 状态。';
      this.render();
    }
  }

  private async connect() {
    if (this.host || this.disposed) return;
    const roots = vscode.workspace.workspaceFolders ?? [];
    if (!roots.length || roots.length !== 1 || roots[0].uri.scheme !== 'file') {
      this.status = '打开一个本机项目文件夹即可开始。';
      this.render();
      return;
    }
    if (!vscode.workspace.isTrusted) {
      this.status = '信任此工作区后才能启动 Kiana。';
      this.render();
      return;
    }
    this.status = '正在连接 Host';
    const root = realpathSync(roots[0].uri.fsPath);
    const host = (this.host = new Host(this.context.asAbsolutePath('bin'), root));
    this.review = new Review(host, (path) =>
      vscode.workspace.textDocuments.some(
        (d) => d.isDirty && d.uri.scheme === 'file' && projectPath(root, d.fileName) === path,
      ),
    );
    this.editor = new EditorReview(root, this.review, this.context);
    this.work = new Work(host, () => this.render());
    await host.start();
    void host.watch(
      this.cursor,
      async (view) => {
        this.error = '';
        this.status = '已连接';
        this.settings = await host.settings();
        this.active = await host.active().catch(() => undefined);
        await this.refresh(view);
      },
      (frame, cursor) => this.event(frame, cursor),
      () => {
        this.status = '正在重新连接';
        this.approvals = [];
        this.settings = undefined;
        this.active = undefined;
        this.terminal?.refresh();
        this.render();
      },
    );
  }

  private async reconnect() {
    if (!this.host) return this.connect();
    if ((this.host.ready && this.busy) || this.submitting || this.work?.busy) {
      this.error = '请在当前操作结束后重连。';
      this.render();
      return;
    }
    this.status = '正在重新连接';
    this.error = '';
    this.approvals = [];
    this.settings = undefined;
    this.active = undefined;
    this.render();
    await this.host.restart();
  }

  private event(frame: Frame, cursor: Cursor) {
    this.cursor = cursor;
    const p = frame.payload;
    if (frame.type === 'message.delta' && p?.role === 'assistant' && p.update === 'text_delta') {
      this.partial = (this.partial + (p.delta ?? '')).slice(-64000);
      if (!this.paint)
        this.paint = setTimeout(() => {
          this.paint = undefined;
          this.render();
        }, 60);
    }
    if (frame.type === 'tool.started') {
      this.tool = p?.tool_name ?? '';
      this.render();
    }
    if (frame.type === 'tool.finished') this.tool = '';
    if (/^(run\.|turn\.|approval\.|attention|config\.|tool\.finished|foreground\.)/.test(frame.type)) {
      this.schedule();
    }
  }

  private schedule() {
    if (this.disposed || this.timer) return;
    this.timer = setTimeout(() => {
      this.timer = undefined;
      void this.safe(() => this.refresh());
    }, 80);
  }

  private async refresh(initial?: Snapshot) {
    const host = this.host;
    if (!host?.ready || this.disposed) return;
    if (this.refreshing) {
      this.requested = true;
      return;
    }
    this.refreshing = true;
    try {
      const view = initial ?? (await host.snapshot());
      const cards = await host.approvals(view);
      const history = await host.history(view.session_id);
      this.snapshot = view;
      this.approvals = cards;
      this.terminal?.refresh();
      this.messages = history.flatMap(asMessage);
      this.busy = Boolean(view.active_turn);
      if (!this.busy) {
        this.partial = '';
        this.tool = '';
        const start = this.pending;
        if (start && !this.submitting && this.review) {
          this.pending = undefined;
          if (start.session === view.session_id) {
            const result = await this.review.collect(start, history);
            if (result.skipped) this.error = '部分文件已有改动或无法核对来源，请在源代码管理中手动查看。';
            this.editor?.changed();
            if (result.open) await this.editor?.open(result.open);
          }
        }
      }
      await this.context.workspaceState.update('foreground', {
        session: view.session_id,
        seq: view.watermark_seq,
      });
      this.render();
    } finally {
      this.refreshing = false;
      if (this.requested) {
        this.requested = false;
        this.schedule();
      }
    }
  }

  private async send(text: string) {
    const host = this.host;
    if (!host?.ready || !text.trim() || text.length > 32000) return;
    this.error = '';
    if (this.mode === 'work') {
      await this.work?.send(text.trim());
      return;
    }
    if (this.submitting || this.busy || !this.review) return;
    this.submitting = true;
    this.render();
    try {
      const view = await host.snapshot();
      const start = await this.review.baseline(view.session_id).catch(() => undefined);
      for (const doc of vscode.workspace.textDocuments) {
        if (!doc.isDirty || doc.uri.scheme !== 'file') continue;
        const path = projectPath(host.root, doc.fileName);
        if (path) start?.exclusions.add(path);
      }
      this.pending = start;
      await host.prompt(view, text.trim());
      this.busy = true;
      if (!start) this.error = '当前无法验证 Git 基线，文件改动请手动审查。';
    } catch (err) {
      this.pending = undefined;
      throw err;
    } finally {
      this.submitting = false;
      this.render();
      this.schedule();
    }
  }

  private async decide(card: Approval, allow: boolean) {
    try {
      if (!this.host || !this.approvals.includes(card)) throw new HostError('E_CONFLICT');
      await this.host.decide(card, allow);
      this.error = '';
      return true;
    } catch (err) {
      this.error = err instanceof HostError ? err.message : '未能提交，请检查请求是否仍待审批。';
      return false;
    } finally {
      this.schedule();
      this.render();
    }
  }

  private async workDecision(taskId: string, index: number) {
    const work = this.work;
    const ticket = work?.tickets.find((t) => t.taskId === taskId);
    if (!work || !ticket) return;
    const choice = work.decisions(ticket)[index];
    if (!choice) return;
    const ok = await vscode.window.showWarningMessage(
      choice.label,
      { modal: true, detail: choice.detail },
      '确认',
    );
    if (ok === '确认') await work.decide(choice);
  }

  private async chooseModel(level = false) {
    const host = this.host;
    if (!host?.ready || this.busy || this.submitting) return;
    let provider = this.active?.provider,
      model = this.active?.model_id,
      thinking: string | undefined;
    if (level && provider && model) {
      const choices = this.active?.supported_thinking_levels ?? [];
      if (!choices.length) return;
      thinking = await vscode.window.showQuickPick(choices, { title: '思考强度 · ' + model });
      if (!thinking || thinking === this.active?.thinking_level) return;
    } else {
      const configured = await host.models();
      const add = {
        label: '配置上游…',
        description: '使用终端的 /model add',
        provider: '',
        id: '',
        detail: '',
      };
      const choice = await vscode.window.showQuickPick([...configured, add], {
        title: 'Kiana · 可用模型',
        matchOnDescription: true,
      });
      if (!choice) return;
      if (choice === add) {
        this.newTerminal(false);
        void vscode.window.showInformationMessage(
          '在终端中输入 /model add 配置上游。完成后在设置里重连 Host。',
        );
        return;
      }
      provider = choice.provider;
      model = choice.id;
    }
    if (!provider || !model) return;
    const label = [provider, model, thinking].filter(Boolean).join(' · ');
    const confirm = await vscode.window.showWarningMessage(
      '将选择保存为默认值？',
      { modal: true, detail: label },
      '保存',
    );
    if (confirm !== '保存' || this.busy || this.submitting || (await host.snapshot()).active_turn) return;
    this.active = await host.selectModel(provider, model, thinking);
    this.settings = await host.settings();
    this.error = '';
    this.render();
  }

  private async save(key: string, value: unknown, version: number) {
    const host = this.host;
    const field = this.settings?.values.editor.find((s) => s.key === key);
    const option = field?.options?.find((o) => o.value === value && !o.disabled);
    if (
      !host?.ready ||
      !field ||
      field.disabled ||
      this.settings?.version !== version ||
      this.busy ||
      this.submitting ||
      this.work?.busy ||
      field.value === value
    )
      return;
    if (field.options ? !option : typeof value !== 'boolean') return;
    if (typeof value !== 'boolean' && !isText(value)) return;
    const detail = option?.description ?? field.description;
    const name = option?.label ?? (value ? '开启' : '关闭');
    const title = '将「' + field.label + '」设为「' + name + '」？';
    if (
      (await vscode.window.showWarningMessage(
        title,
        {
          modal: true,
          detail: detail + '\n将保存为个人默认值并重新连接本机 Host，其他项目也可使用该设置。',
        },
        '保存',
      )) !== '保存'
    ) {
      this.render();
      return;
    }
    if ((await host.snapshot()).active_turn || this.submitting || this.work?.busy) return;
    try {
      host.save(key, value, version);
    } catch {
      this.settings = await host.settings();
      this.error = '设置已变化或当前策略不允许写入，请刷新并核对。';
      this.render();
      return;
    }
    await this.reconnect();
  }

  private openApprovals() {
    if (!this.host) return;
    const pty = (this.terminal = new ApprovalTerminal(
      () => this.approvals,
      (card, yes) => this.decide(card, yes),
    ));
    const terminal = vscode.window.createTerminal({ name: 'Kiana 审批', pty, isTransient: true });
    this.context.subscriptions.push(terminal);
    terminal.show();
  }
  private newTerminal(work: boolean) {
    if (!this.host || !vscode.workspace.isTrusted) return;
    vscode.window
      .createTerminal({
        name: work ? 'Kiana Work' : 'Kiana Agent',
        cwd: this.host.root,
        shellPath: join(this.host.bin, 'kiana'),
        shellArgs: work ? ['work'] : [],
      })
      .show();
  }

  private async hunk(...args: unknown[]) {
    const [path, id, action] = args;
    if (
      !this.host?.ready ||
      this.busy ||
      this.submitting ||
      !this.review ||
      !isText(path) ||
      !isText(id) ||
      (action !== 'accept' && action !== 'revert')
    )
      return;
    try {
      await this.review.act(path, id, action);
      this.error = '';
      this.editor?.changed();
      if (this.review.changes.has(path)) await this.editor?.open(path);
      else await this.closePreview(path);
    } catch {
      this.error = '文件已变化或含有未保存的编辑，请在源代码管理中核对。';
    }
    this.render();
  }
  private async closePreview(path: string) {
    const input = vscode.window.tabGroups.activeTabGroup.activeTab?.input;
    if (
      input instanceof vscode.TabInputTextDiff &&
      input.original.scheme === 'kiana-before' &&
      input.modified.fsPath === join(this.host!.root, path)
    ) {
      await command('workbench.action.closeActiveEditor');
    }
  }
  private async undo() {
    if (!this.host?.ready || this.busy || this.submitting || !this.review?.canUndo) return;
    const path = await this.review.undo();
    this.editor?.changed();
    this.render();
    await this.editor?.open(path);
  }

  resolveWebviewView(view: vscode.WebviewView) {
    this.view = view;
    const web = view.webview;
    web.options = { enableScripts: true, localResourceRoots: [this.media] };
    const base = web.asWebviewUri(this.media).toString();
    const nonce = randomBytes(18).toString('hex');
    web.html = readFileSync(join(this.media.fsPath, 'index.html'), 'utf8')
      .replaceAll('$CSP', web.cspSource)
      .replaceAll('$NONCE', nonce)
      .replaceAll('$MEDIA', base);
    web.onDidReceiveMessage((m) => void this.safe(() => this.receive(m)));
    view.onDidChangeVisibility(() => this.work?.show(this.mode === 'work' && view.visible));
    view.onDidDispose(() => {
      this.view = undefined;
      this.work?.show(false);
    });
  }

  private async receive(input: unknown) {
    if (!input || typeof input !== 'object') return;
    const m = input as Record<string, unknown>;
    switch (m.action) {
      case 'ready':
        this.render();
        return;
      case 'open':
        await command('vscode.openFolder');
        return;
      case 'trust':
        await command('workbench.trust.manage');
        return;
      case 'reconnect':
        return this.reconnect();
      case 'mode':
        if (m.value !== 'agent' && m.value !== 'work') return;
        this.mode = m.value;
        this.work?.show(this.mode === 'work');
        this.render();
        return;
      case 'send':
        if (isText(m.text)) await this.send(m.text);
        return;
      case 'stop':
        if (
          this.mode === 'agent' &&
          this.snapshot?.active_turn &&
          m.id === this.snapshot.active_turn.turn_id
        )
          await this.host?.interrupt(this.snapshot);
        return;
      case 'refreshSettings':
        if (this.host?.ready) {
          this.settings = await this.host.settings();
          this.active = await this.host.active().catch(() => undefined);
          this.render();
        }
        return;
      case 'model':
        return this.chooseModel();
      case 'thinking':
        return this.chooseModel(true);
      case 'terminal':
        this.openApprovals();
        return;
      case 'workTerminal':
        this.newTerminal(true);
        return;
      case 'activity':
        await command('kiana.activity.focus');
        return;
      case 'decision': {
        const item = this.approvals.find((a) => a.approval_id === m.id && a.decision_seq === m.seq);
        if (item && typeof m.allow === 'boolean') await this.decide(item, m.allow);
        return;
      }
      case 'workDecision':
        if (isText(m.id) && typeof m.index === 'number') await this.workDecision(m.id, m.index);
        return;
      case 'diff':
        if (isText(m.path)) await this.editor?.open(m.path);
        return;
      case 'hunk':
        return this.hunk(m.path, m.id, m.choice);
      case 'undo':
        return this.undo();
      case 'save':
        if (isText(m.key) && typeof m.version === 'number') await this.save(m.key, m.value, m.version);
        return;
    }
  }

  private render() {
    if (this.disposed) return;
    const agent = this.mode === 'agent';
    const work = this.work;
    const running = this.busy || this.submitting;
    const changes = [...(this.review?.changes.values() ?? [])];
    this.activity.render([
      ...(running ? [{ icon: 'sync~spin', label: 'Agent', detail: this.tool || '处理中' }] : []),
      ...this.approvals.map((a) => ({ icon: 'shield', label: '等待审批', detail: a.risk })),
      ...(work?.busy ? [{ icon: 'sync~spin', label: 'Work', detail: '管家正在处理' }] : []),
      ...(work?.active ?? []).map((t) => ({ icon: 'tasklist', label: t.objective, detail: t.state })),
      ...changes.map((file) => ({
        icon: 'diff',
        label: file.path,
        detail: file.hunks.length + ' 处待审查',
      })),
    ]);
    void this.view?.webview.postMessage({
      action: 'state',
      mode: this.mode,
      ready: this.host?.ready === true,
      status: this.status,
      canConnect: !!this.host,
      trusted: vscode.workspace.isTrusted,
      folder: vscode.workspace.workspaceFolders?.[0]?.name,
      busy: agent ? running : work?.busy,
      turnId: agent ? this.snapshot?.active_turn?.turn_id : undefined,
      error: this.error || (!agent ? work?.warning : ''),
      partial: agent ? this.partial : '',
      tool: agent ? this.tool : '',
      messages: agent ? this.messages : (work?.messages ?? []),
      approvals: agent
        ? this.approvals.map((a) => ({
            id: a.approval_id,
            seq: a.decision_seq,
            risk: a.risk,
            resources: a.affected_resources,
            detail: displayArgs(a),
            allow: reviewable(a),
          }))
        : [],
      changes: agent
        ? changes.map((c) => ({
            path: c.path,
            hunks: c.hunks.map((h) => ({ id: h.hunk_id, line: changedLine(h) })),
          }))
        : [],
      canUndo: agent && this.review?.canUndo,
      model: this.active?.configured ? this.active.model_id : '',
      thinking: this.active?.effective_thinking,
      hasLevels: (this.active?.supported_thinking_levels?.length ?? 0) > 1,
      settings: this.settings?.values.editor,
      version: this.settings?.version,
      location: work?.destination,
      tickets: agent
        ? []
        : (work?.tickets ?? []).map((t) => ({
            id: t.taskId,
            objective: t.objective,
            project: t.project,
            state: t.state,
            decisions: work?.decisions(t).map((d) => d.label),
          })),
    });
  }

  async close() {
    this.disposed = true;
    if (this.timer) clearTimeout(this.timer);
    if (this.paint) clearTimeout(this.paint);
    this.work?.dispose();
    await this.host?.stop();
  }
}
