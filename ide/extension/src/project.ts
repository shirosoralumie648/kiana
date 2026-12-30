import { hasUnreadFailure, workProjection } from './work_projection';
import { buildRecordView, emptyRecord, lastAssistantText, type RecordView } from './record';
import * as vscode from 'vscode';
import { createHash, randomBytes } from 'node:crypto';
import { readFileSync, realpathSync } from 'node:fs';
import { join, sep } from 'node:path';
import { composePrompt, isSensitivePath, parseTags, type ComposerTag } from './composer';
import type { Panel } from './extension';
import { modelPatch, providerId, providerPatch, publicCatalog, type Catalog } from './providers';
import {
  Host,
  HostError,
  asMessage,
  type Interruption,
  displayArgs,
  withTurnUsage,
  reviewable,
  executable,
  runFailure,
  settledCommand,
} from './host';
import type {
  Active,
  Approval,
  Cursor,
  Entry,
  Frame,
  Message,
  ProjectEnvironment,
  RecoverResult,
  SessionModelInfo,
  SessionStats,
  Snapshot,
  Settings,
} from './host';
import { Review, changedLine, projectPath } from './review';
import type { Baseline } from './review';
import { EditorReview, ApprovalTerminal } from './editor';
import { Work } from './work';
import { conversationAction } from './conversation_actions';
import { restoreCheckpoint, undoCheckpoint } from './review_checkpoints';
import { ConversationTerminal } from './conversation_terminal';
import { planningAction, type Dialog } from './planning';
import {
  DEFAULT_TITLE,
  addTab,
  autoTitle,
  closeTab,
  emptyStore,
  ensureConversation,
  findConversation,
  mergeHostSessions,
  parseStore,
  removeConversation as removeRecord,
  renameConversation as renameRecord,
  serializeStore,
  setArchived,
  type ConversationRecord,
  type ConversationStatus,
  type ConversationStore,
} from './conversations';

type ModelRequest = { host: Host; version: number; sessionId: string; again: boolean; done: Promise<void> };

// `entry` is the end of the conversation when the message was sent, `seq` the
// Host's receipt. Together they tell whether the turn left any trace.
type Waiting = { text: string; entry: string | undefined; seq?: number; tags?: ComposerTag[] };

type CandidateItem = {
  kind: string;
  label: string;
  token?: string;
  path?: string;
  line?: number;
  text?: string;
};

// 入队时的对话去向：模型或计划模式变了，就取回核对，不自动发出。
type QueueDestination = { model: string; planning: string };

type QueueItem = { id: number; text: string; tags?: ComposerTag[]; destination: QueueDestination };

// 每个对话各自保存草稿、审批、待审改动和滚动所需的现场，切走再切回来不丢。
type ConversationState = {
  messages: Message[];
  approvals: Approval[];
  busy: boolean;
  partial: string;
  tool: string;
  toolOutput: string;
  reviewPath: string | undefined;
  pending: Baseline | undefined;
  unsent:
    | {
        id: number;
        mode: 'agent' | 'work';
        workDraft?: number | undefined;
        text: string;
        tags?: ComposerTag[];
      }
    | undefined;
  failure: string;
  error: string;
  fallbackNotice: string;
  planningDialogs: Dialog[];
  snapshot: Snapshot | undefined;
  lastEntry: string | undefined;
  waiting: Waiting | undefined;
  notifiedInterruption: string | undefined;
  stats: SessionStats | undefined;
  record: RecordView | undefined;
};

type ConversationItem = {
  id: string;
  title: string;
  updatedAt: number;
  changedFiles: number;
  status: ConversationStatus;
  archived: boolean;
  source: 'ide' | 'terminal';
};

const command = vscode.commands.executeCommand;
const isText = (value: unknown): value is string => typeof value === 'string';
const reason = (err: unknown) =>
  err instanceof HostError ? err.message : '操作未完成，请核对当前项目和 Host 状态。';

export class Project {
  private static readonly cursorWrites = new Map<string, Promise<void>>();
  readonly scope = randomBytes(12).toString('hex');
  readonly storageKey: string;
  private disposables: vscode.Disposable[] = [];
  private lastCount = 0;
  private catalog: Catalog | undefined;
  private editing = false;
  private queuedList: Record<string, unknown> | undefined;
  private host: Host | undefined;
  private snapshot: Snapshot | undefined;
  private planningDialogs: Dialog[] = [];
  private planningPoll: NodeJS.Timeout | undefined;
  private reviews = new Map<string, Review>();
  private editor: EditorReview | undefined;
  private terminal: ApprovalTerminal | undefined;
  private approvals: Approval[] = [];
  private work: Work | undefined;
  private workHidden = false;
  private environment: ProjectEnvironment | undefined;
  private environmentStatus: vscode.StatusBarItem | undefined;
  private environmentSeq = 0;
  private readonly environmentAsked = new Set<string>();

  private active: Active | undefined;
  private settings: Settings | undefined;
  private messages: Message[] = [];
  private sessionModel: SessionModelInfo | undefined;
  private modelSessionId: string | undefined;
  private modelHost: Host | undefined;
  private modelRpcInflight: ModelRequest | undefined;
  private previousSessionModel: { provider: string; id: string } | undefined;
  private modelSwitchError = '';
  private modelSwitching = false;
  private thumbnails = new Map<string, string>();
  private thumbnailNotes = new Map<string, string>();
  private thumbnailInflight = new Set<string>();
  private thumbnailRequested = new Set<string>();
  private thumbnailEvicted = new Set<string>();
  private thumbnailRunning = false;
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
  // Why the last message did not run. Reconnecting must not hide it.
  private failure = '';
  // The model that actually answered was a fallback, and why.
  private fallbackNotice = '';
  // A message that never ran. The panel puts it back into the input box.
  private unsent: ConversationState['unsent'];
  private unsentCount = 0;
  private activeFile: string | undefined;
  private queues = new Map<string, QueueItem[]>();
  private queueSeq = 0;
  private queuePaused = new Map<string, string>();
  private queueAdvancing = false;
  private readonly editingQueues = new Set<string>();
  private sentHistory = new Map<string, string[]>();
  private composerNotices = new Map<string, string>();
  private modelChoices: { provider: string; id: string; label: string }[] = [];
  private modelChoicesSource: { host: Host; version: number } | undefined;
  private candidateCache: { at: number; paths: string[] } | undefined;
  private candidateFilesRevision = 0;
  private candidateRequest: { seq: number; source: vscode.CancellationTokenSource } | undefined;
  private pendingSelection: ComposerTag | undefined;
  private notifiedInterruption: string | undefined;
  // Handed to the Host, which has not started the turn yet.
  private waiting: Waiting | undefined;
  private lastEntry: string | undefined;
  private rereadError = '';
  private rereadDelay = 500;
  private rereadTimer: NodeJS.Timeout | undefined;
  private status = '正在连接 Host';
  private tool = '';
  private toolOutput = '';
  private readonly outputTerminal = new ConversationTerminal();
  private mode: 'agent' | 'work' = 'agent';
  private modeRevision = 0;
  private readonly returnedQueues = new Map<string, NonNullable<ConversationState['unsent']>>();

  private readonly storeKey: string;
  private store: ConversationStore = emptyStore();
  private states = new Map<string, ConversationState>();
  private stats: SessionStats | undefined;
  private record: RecordView | undefined;
  private recordLoad = 0;
  private recordOpen = false;
  private recordPending: Promise<void> | undefined;
  private recordPendingSeq = -1;
  private compacting = false;
  private switching = false;
  private sessionUncertain = false;
  private restoreChecked = false;
  // 每次主动切会话递增；旧的 watch 回调看到 generation 变了就不再用过期快照覆盖。
  private sessionGeneration = 0;
  private refreshWait: Promise<void> | undefined;
  private pendingView: Snapshot | undefined;
  private postedConversationsKey = '';
  private postedConversations: ConversationItem[] = [];

  private noticeKey(): string {
    return this.mode + ':' + (this.snapshot?.session_id ?? '');
  }

  private get composerNotice(): string {
    return this.composerNotices.get(this.noticeKey()) ?? '';
  }

  private set composerNotice(value: string) {
    const key = this.noticeKey();
    if (value) this.composerNotices.set(key, value);
    else this.composerNotices.delete(key);
  }

  constructor(
    private panel: Panel,
    readonly root: string,
    public name: string,
  ) {
    this.storageKey = 'foreground.' + createHash('sha256').update(root).digest('hex');
    this.storeKey = this.storageKey + '.conversations';
    this.cursor = this.context.workspaceState.get<Cursor>(this.storageKey);
    this.store = parseStore(this.context.workspaceState.get(this.storeKey));
    this.environmentStatus = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 19);
    this.environmentStatus.command = 'kiana.projectEnvironment';
    const invalidateFiles = () => {
      this.candidateCache = undefined;
      this.candidateFilesRevision++;
    };
    this.disposables.push(
      this.environmentStatus,
      vscode.window.onDidChangeActiveTextEditor(() => {
        if (this.selected) {
          void this.refreshEnvironment();
          this.updateActiveFile();
        }
      }),
      vscode.workspace.onDidChangeWorkspaceFolders(() => {
        invalidateFiles();
        this.cancelCandidates();
      }),
    );
    const watcher = vscode.workspace.createFileSystemWatcher('**/*');
    this.disposables.push(
      watcher,
      watcher.onDidCreate(invalidateFiles),
      watcher.onDidDelete(invalidateFiles),
    );
  }
  get pendingCount() {
    return this.approvals.length;
  }
  private get context() {
    return this.panel.context;
  }
  private get selected() {
    return !this.disposed && this.panel.current === this;
  }
  private get view() {
    return this.selected ? this.panel.view : undefined;
  }
  private get review(): Review | undefined {
    const host = this.host;
    const id = this.snapshot?.session_id || this.store.active;
    if (!host || !id) return undefined;
    let review = this.reviews.get(id);
    if (!review) {
      const root = host.root;
      review = new Review(host, (path) =>
        vscode.workspace.textDocuments.some(
          (d) => d.isDirty && d.uri.scheme === 'file' && projectPath(root, d.fileName) === path,
        ),
      );
      this.reviews.set(id, review);
    }
    return review;
  }
  private get workVisible() {
    return !this.workHidden && !!this.root && this.view?.visible === true && vscode.workspace.isTrusted;
  }
  visible(visible: boolean) {
    this.workHidden = !visible;
    this.work?.show(visible && this.workVisible);
    if (!this.selected) this.environmentStatus?.hide();
    else this.updateEnvironmentStatus();
    if (visible && this.host?.ready) this.schedule();
    if (!visible) this.cancelCandidates();
  }

  async safe(action: () => unknown) {
    try {
      await action();
    } catch (err) {
      this.error = reason(err);
      this.render();
    }
  }

  async connect() {
    if (this.host || this.disposed) return;

    if (!this.root) {
      this.status = '打开本机项目文件夹即可开始。';
      this.render();
      return;
    }
    if (!vscode.workspace.isTrusted) {
      this.status = '信任此工作区后才能启动 Kiana。';
      this.render();
      return;
    }
    this.status = '正在连接 Host';
    const root = this.root;
    const host = (this.host = new Host(this.context.asAbsolutePath('bin'), root));
    this.editor = new EditorReview(root, () => this.review, this.scope);
    try {
      await host.start();
    } catch (error) {
      this.host = undefined;
      this.editor.dispose();
      this.status = '无法连接 Host';
      throw error;
    }
    if (this.disposed) {
      await host.stop();
      return;
    }
    // A failed startup must never publish a reusable Work epoch.
    this.work = new Work(host, () => this.render());
    let verifyingStream = false;
    void host.watch(
      this.cursor,
      async (view) => {
        const generation = this.sessionGeneration;
        const version = host.syncVersion;
        const current = () =>
          this.host === host &&
          host.readable &&
          host.syncVersion === version &&
          this.sessionGeneration === generation &&
          !this.disposed;
        this.error = '';
        this.status = '正在同步';
        const settings = await host.settings();
        if (!current()) return;
        const active = await host.active().catch(() => undefined);
        if (!current()) return;
        this.settings = settings;
        this.active = active;
        await this.refresh(view);
        if (!current()) return;
      },
      (frame, cursor) => {
        if (this.host === host && !this.disposed && cursor.session === this.snapshot?.session_id)
          this.event(frame, cursor);
      },
      () => {
        this.status = '正在重新连接';
        this.planningDialogs = [];
        this.partial = '';
        this.approvals = [];
        this.busy = false;
        this.settings = undefined;
        this.active = undefined;
        this.environment = undefined;
        this.terminal?.refresh();
        this.render();
      },
      (checking, lastSync) => {
        if (this.host !== host || this.disposed) return;
        const initialized = this.status === '正在同步' && !checking;
        const recovered = verifyingStream && !checking;
        verifyingStream = checking;
        this.status = `${checking ? '正在核对' : '已连接'}，最后同步于 ${new Date(lastSync).toLocaleTimeString()}`;
        this.render();
        if (initialized) {
          const version = host.syncVersion;
          void this.restoreActive().then(() => {
            if (this.host !== host || !host.ready || host.syncVersion !== version || this.disposed) return;
            // The initial snapshot is readable before the subscription is ready.
            // Start model reads only after the first event and tab restoration.
            this.syncSessionModel();
            void this.loadModelChoices();
            void this.pollPlanning();
            void this.refreshEnvironment();
            if (!this.busy && !this.failure && !this.snapshot?.interruption) void this.advanceQueue();
          });
        } else if (recovered && host.ready) {
          // A silent stream that caught up has a new syncVersion but no new snapshot callback.
          this.syncSessionModel();
          void this.loadModelChoices();
        }
      },
    );
  }

  async reconnect() {
    if (!this.host) {
      await this.connect();
      if (this.workVisible) this.visible(true);
      return;
    }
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

  private async persistCursor(view: Snapshot, current: () => boolean): Promise<void> {
    const previous = Project.cursorWrites.get(this.storageKey) ?? Promise.resolve();
    const write = previous
      .catch(() => {})
      .then(() => {
        if (!current()) return Promise.resolve();
        return Promise.resolve(
          this.context.workspaceState.update(this.storageKey, {
            session: view.session_id,
            seq: view.watermark_seq,
          }),
        );
      });
    Project.cursorWrites.set(this.storageKey, write);
    try {
      await write;
    } finally {
      if (Project.cursorWrites.get(this.storageKey) === write) Project.cursorWrites.delete(this.storageKey);
    }
  }

  private persistStore(): Promise<void> {
    this.store.version = 1;
    return Promise.resolve(this.context.workspaceState.update(this.storeKey, serializeStore(this.store)));
  }

  private saveCurrentState() {
    const id = this.snapshot?.session_id || this.store.active;
    if (!id) return;
    this.states.set(id, {
      messages: this.messages,
      approvals: this.approvals,
      busy: this.busy,
      partial: this.partial,
      tool: this.tool,
      toolOutput: this.toolOutput,
      reviewPath: this.reviewPath,
      pending: this.pending,
      unsent: this.unsent,
      failure: this.failure,
      error: this.error,
      fallbackNotice: this.fallbackNotice,
      planningDialogs: this.planningDialogs,
      snapshot: this.snapshot,
      lastEntry: this.lastEntry,
      waiting: this.waiting,
      notifiedInterruption: this.notifiedInterruption,
      stats: this.stats,
      record: this.record,
    });
  }

  private loadState(id: string) {
    const saved = this.states.get(id);
    if (saved) {
      this.messages = saved.messages;
      this.approvals = saved.approvals;
      this.busy = saved.busy;
      this.partial = saved.partial;
      this.tool = saved.tool;
      this.toolOutput = saved.toolOutput;
      this.reviewPath = saved.reviewPath;
      this.pending = saved.pending;
      this.unsent = saved.unsent;
      this.failure = saved.failure;
      this.error = saved.error;
      this.fallbackNotice = saved.fallbackNotice ?? '';
      this.planningDialogs = saved.planningDialogs;
      this.snapshot = saved.snapshot;
      this.lastEntry = saved.lastEntry;
      this.waiting = saved.waiting;
      this.notifiedInterruption = saved.notifiedInterruption;
      this.stats = saved.stats;
      this.record = saved.record && !saved.record.loading ? saved.record : undefined;
    } else {
      this.messages = [];
      this.approvals = [];
      this.busy = false;
      this.partial = '';
      this.tool = '';
      this.toolOutput = '';
      this.reviewPath = undefined;
      this.pending = undefined;
      this.unsent = undefined;
      this.failure = '';
      this.error = '';
      this.fallbackNotice = '';
      this.planningDialogs = [];
      this.snapshot = undefined;
      this.lastEntry = undefined;
      this.waiting = undefined;
      this.notifiedInterruption = undefined;
      this.stats = undefined;
      this.record = undefined;
    }
    if (this.planningPoll) {
      clearTimeout(this.planningPoll);
      this.planningPoll = undefined;
    }
  }

  /** 采纳 Host 当前会话；返回 true 表示首次连接时先保留上次持久化的活动标签，等 restoreActive 切换。 */
  private adoptSession(view: Snapshot): boolean {
    const previous = this.snapshot?.session_id;
    const persisted = this.store.active;
    const keepActive =
      previous === undefined &&
      persisted !== '' &&
      persisted !== view.session_id &&
      findConversation(this.store, persisted) !== undefined;
    if (previous !== undefined && previous !== view.session_id) {
      this.recordLoad++;
      this.saveCurrentState();
      this.loadState(view.session_id);
      this.snapshot = view;
      ensureConversation(this.store, view.session_id, Date.now(), { source: 'ide' });
      addTab(this.store, view.session_id);
      this.store.active = view.session_id;
      this.editor?.changed();
      return false;
    }
    if (previous === undefined && !keepActive) {
      this.loadState(view.session_id);
      this.snapshot = view;
      ensureConversation(this.store, view.session_id, Date.now(), { source: 'ide' });
      addTab(this.store, view.session_id);
      this.store.active = view.session_id;
      return false;
    }
    this.snapshot = view;
    ensureConversation(this.store, view.session_id, Date.now(), { source: 'ide' });
    if (keepActive) return true;
    if (!this.store.tabs.includes(view.session_id)) addTab(this.store, view.session_id);
    this.store.active = view.session_id;
    return false;
  }

  private updateActiveRecord(view: Snapshot, history: Entry[], setActive: boolean) {
    const record = ensureConversation(this.store, view.session_id, Date.now(), { source: 'ide' });
    if (!record.customTitle) {
      const firstUser = history.flatMap(asMessage).find((m) => m.role === 'user' && m.text.trim());
      if (firstUser) record.title = autoTitle(firstUser.text);
    }
    const review = this.reviews.get(view.session_id);
    if (review) {
      record.changedFiles = new Set(review.turns.flatMap((turn) => [...turn.changes.keys()])).size;
    }
    record.status = record.archived
      ? 'archived'
      : this.busy
        ? 'running'
        : this.approvals.length
          ? 'waiting'
          : 'idle';
    record.contextTokens = this.stats?.contextUsage?.tokens ?? record.contextTokens;
    record.updatedAt = Math.max(record.updatedAt, Date.now());
    if (setActive) this.store.active = view.session_id;
  }

  private async restoreActive() {
    if (this.restoreChecked || this.disposed) return;
    this.restoreChecked = true;
    const host = this.host;
    const active = this.store.active;
    if (!host?.ready || !active || active === this.snapshot?.session_id) return;
    if (!findConversation(this.store, active)) return;
    const switched = await this.selectConversation(active);
    if (!switched && this.snapshot?.session_id) {
      this.store.active = this.snapshot.session_id;
      await this.persistStore();
      this.render();
    }
  }

  private async resubscribe(host: Host, accepts: (session: string) => boolean) {
    const ready = await host.resync(accepts);
    if (
      !ready ||
      this.disposed ||
      this.host !== host ||
      !host.ready ||
      !this.snapshot ||
      !accepts(this.snapshot.session_id)
    )
      throw new HostError('E_UNAVAILABLE');
  }

  private finishSwitch() {
    this.switching = false;
    this.render();
    if (!this.error && !this.busy && !this.failure && !this.snapshot?.interruption)
      void this.advanceQueue();
  }

  /** 新开一个空白对话；当前任务在跑时也允许，旧对话的状态先保存。 */
  async newConversation() {
    if (this.switching) return;
    const host = this.host;
    if (!host?.ready) {
      this.error = '还没连上 Host，无法新开对话。';
      this.render();
      return;
    }
    this.switching = true;
    this.render();
    try {
      this.error = '';
      this.failure = '';
      this.fallbackNotice = '';
      this.sessionGeneration++;
      const previous = this.snapshot?.session_id;
      await host.newSession();
      await this.resubscribe(host, (id) => !!id && id !== previous);
      this.editor?.changed();
      this.render();
    } catch (err) {
      this.sessionUncertain = true;
      this.error = '无法确认当前对话，请等待重新读取：' + reason(err);
      this.schedule();
    } finally {
      this.finishSwitch();
    }
  }

  private async selectConversation(id: string): Promise<boolean> {
    if (this.switching) return false;
    const record = findConversation(this.store, id);
    if (!record) return false;
    const host = this.host;
    if (!host?.ready) {
      this.error = '还没连上 Host，无法切换对话。';
      this.render();
      return false;
    }
    if (record.archived) {
      record.archived = false;
      record.status = 'idle';
      record.updatedAt = Date.now();
    }
    if (this.snapshot?.session_id === id) {
      addTab(this.store, id);
      this.store.active = id;
      await this.persistStore();
      this.render();
      return true;
    }
    this.switching = true;
    this.render();
    let switched = false;
    try {
      this.error = '';
      this.sessionGeneration++;
      await host.switchSession(record.sessionPath || record.id);
      switched = true;
      await this.resubscribe(host, (current) => current === id);
      addTab(this.store, id);
      await this.persistStore();
      this.render();
      return true;
    } catch (err) {
      if (
        !switched &&
        err instanceof HostError &&
        ['E_SESSION_BUSY', 'E_CONFLICT', 'E_BUSY'].includes(err.code)
      ) {
        this.error = '这个对话正在终端或其他窗口打开，不能在这里切换；当前对话没有改动。';
      } else {
        this.sessionUncertain = true;
        this.error = '无法确认当前对话，请等待重新读取：' + reason(err);
        this.schedule();
      }
      return false;
    } finally {
      this.finishSwitch();
    }
  }

  private async closeConversation(id: string) {
    const index = this.store.tabs.indexOf(id);
    if (index < 0 || this.switching) return;
    if (this.store.active === id && this.store.tabs.length > 1) {
      const remaining = this.store.tabs.filter((tab) => tab !== id);
      const target = remaining[Math.min(index, remaining.length - 1)];
      const switched = await this.selectConversation(target);
      // A failed or superseded switch must leave the old tab and its state intact.
      if (!switched || this.snapshot?.session_id !== target || this.store.active !== target) return;
    }
    closeTab(this.store, id);
    await this.persistStore();
    this.render();
  }

  private async renameConversation(id: string, name: string) {
    const title = name.replace(/\s+/g, ' ').trim();
    if (!title) {
      this.error = '对话标题不能为空。';
      this.render();
      return;
    }
    if (!renameRecord(this.store, id, title, Date.now())) return;
    await this.persistStore();
    const host = this.host;
    if (host?.ready && this.snapshot?.session_id === id) {
      await host.setSessionName(title).catch(() => undefined);
    }
    this.error = '';
    this.render();
  }

  private async archiveConversation(id: string, archived: boolean) {
    if (!setArchived(this.store, id, archived, Date.now())) return;
    await this.persistStore();
    if (archived && this.snapshot?.session_id === id) {
      const next = this.store.tabs[0] ?? this.store.items.find((c) => !c.archived && c.id !== id)?.id;
      if (next) await this.selectConversation(next);
      else await this.newConversation();
    } else {
      this.render();
    }
  }

  private async deleteConversation(id: string) {
    const wasActive = this.snapshot?.session_id === id || this.store.active === id;
    removeRecord(this.store, id);
    this.states.delete(id);
    this.returnedQueues.delete(id);
    this.reviews.delete(id);
    await this.persistStore();
    if (wasActive) {
      const next = this.store.tabs[0] ?? this.store.items.find((c) => !c.archived)?.id;
      if (next) await this.selectConversation(next);
      else await this.newConversation();
    } else {
      this.render();
    }
  }

  private async forkConversation(entry: string) {
    if (this.switching) return;
    const host = this.host;
    const parent = this.snapshot?.session_id;
    if (!host?.ready || !parent) {
      this.error = '还没连上 Host，无法从这条消息分支。';
      this.render();
      return;
    }
    if (this.busy || this.submitting) {
      this.error = '当前任务还没结束，结束后再分支。';
      this.render();
      return;
    }
    this.switching = true;
    this.render();
    try {
      this.error = '';
      this.sessionGeneration++;
      const result = await host.fork(entry);
      await this.resubscribe(host, (id) => !!id && id !== parent);
      const id = this.snapshot?.session_id;
      if (id && id !== parent) {
        const record = ensureConversation(this.store, id, Date.now(), { source: 'ide', parentId: parent });
        record.parentId = parent;
        if (!record.customTitle && record.title === DEFAULT_TITLE && result.text) {
          record.title = autoTitle(result.text);
        }
        addTab(this.store, id);
        this.store.active = id;
        await this.persistStore();
      }
      this.editor?.changed();
      this.render();
    } catch (err) {
      this.sessionUncertain = true;
      this.error = '无法确认分支后的对话，请等待重新读取：' + reason(err);
      this.schedule();
    } finally {
      this.finishSwitch();
    }
  }

  private async compactConversation() {
    const host = this.host;
    const view = this.snapshot;
    if (!host?.ready || !view) {
      this.error = '还没连上 Host，无法压缩上下文。';
      this.render();
      return;
    }
    if (this.busy || this.submitting || this.compacting) return;
    this.compacting = true;
    this.render();
    try {
      await host.compact(view);
      this.error = '';
      await this.refresh();
    } catch (err) {
      this.error = '压缩没有完成：' + reason(err);
    } finally {
      this.compacting = false;
      this.render();
    }
  }

  private summaryDraft(): string {
    const rows = this.messages.filter((m) => m.role === 'user' || m.role === 'assistant').slice(-12);
    if (!rows.length) return '';
    const lines = rows.map(
      (m) => (m.role === 'user' ? '用户：' : '助手：') + m.text.replace(/\s+/g, ' ').trim().slice(0, 300),
    );
    return ('以下是上一个对话的摘要，请在此基础上继续：\n' + lines.join('\n')).slice(0, 2400);
  }

  private async newConversationWithSummary() {
    const before = this.snapshot?.session_id;
    const summary = this.summaryDraft();
    await this.newConversation();
    if (this.disposed) return;
    const id = this.snapshot?.session_id;
    if (!id || id === before || !summary || !this.host?.ready || this.sessionUncertain) return;
    this.unsent = { id: ++this.unsentCount, mode: 'agent', text: summary };
    const record = ensureConversation(this.store, id, Date.now(), { source: 'ide' });
    if (!record.customTitle) record.title = '续：' + autoTitle(summary.split('\n')[1] ?? '');
    await this.persistStore();
    this.render();
  }

  /** Webview 重新加载后要求下一次渲染带上完整历史列表。 */
  webviewReady() {
    this.cancelCandidates();
    this.panel.readyView = this.view;
    this.postedConversationsKey = '';
    this.render();
    if (this.pendingSelection) {
      const tag = this.pendingSelection;
      this.pendingSelection = undefined;
      void this.view?.webview.postMessage({ action: 'addTag', scope: this.scope, tag, focus: true });
    }
  }

  private webviewIsReady(): boolean {
    return !!this.view && this.panel.readyView === this.view;
  }

  private event(frame: Frame, cursor: Cursor) {
    this.cursor = cursor;
    const p = frame.payload;
    const code = p?.error?.code;
    const started = !this.waiting;
    if (frame.type === 'run.started' || frame.type === 'run.finished' || settledCommand(code))
      this.waiting = undefined;
    if (frame.type === 'run.started') this.fallbackNotice = '';
    if (frame.type === 'run.model_switched') {
      const warning = typeof p?.warning === 'string' ? p.warning : '';
      const to = typeof p?.to === 'string' ? p.to : '';
      this.fallbackNotice =
        warning && to
          ? `${warning}（实际模型：${to}）`
          : warning || (to ? `这次由备用模型 ${to} 回答` : '');
      if (this.fallbackNotice) this.render();
    }
    // A failed model request already has its own row in the conversation.
    if (frame.type === 'run.failed' && code !== 'provider_error') this.notRun(runFailure(code, started));
    if (frame.type === 'run.failed' && code === 'provider_error')
      this.pauseQueue('这一轮失败了，排队消息已暂停。请核对后继续。');
    // The user pressed stop before the turn began.
    if (frame.type === 'run.settled' && p?.aborted && this.waiting)
      this.notRun('已停止。这条消息还没有开始处理。');
    if (frame.type === 'message.delta' && p?.role === 'assistant' && p.update === 'text_delta') {
      this.partial = (this.partial + (p.delta ?? '')).slice(-64000);
      if (!this.paint)
        this.paint = setTimeout(() => {
          this.paint = undefined;
          this.render();
        }, 60);
    }
    // A turn may still be active while its assistant message has already
    // entered history. Never append the next message to that old preview.
    if (
      p?.role === 'assistant' &&
      (frame.type === 'message.started' || frame.type === 'message.finished')
    ) {
      this.partial = '';
      if (frame.type === 'message.finished') this.schedule();
    }
    if (frame.type === 'shell.delta' && typeof p?.delta === 'string') {
      this.outputTerminal.append(p.delta);
      this.toolOutput = (this.toolOutput + p.delta).slice(-16000);
      if (!this.paint)
        this.paint = setTimeout(() => {
          this.paint = undefined;
          this.render();
        }, 60);
    }
    if (frame.type === 'tool.started') {
      this.tool = p?.tool_name ?? '';
      this.toolOutput = '';
      this.render();
    }
    if (frame.type === 'tool.updated' && typeof p?.output === 'string') {
      this.toolOutput = p.output.slice(-16000);
      if (!this.paint)
        this.paint = setTimeout(() => {
          this.paint = undefined;
          this.render();
        }, 60);
    }
    if (frame.type === 'tool.finished') {
      this.tool = '';
      this.toolOutput = '';
    }
    if (
      /^(run\.|turn\.|approval\.|attention|config\.|tool\.(started|finished)|session\.entry_appended|foreground\.)/.test(
        frame.type,
      )
    ) {
      this.schedule();
    }
  }

  private schedule() {
    if (this.disposed || this.timer) return;
    this.timer = setTimeout(() => {
      this.timer = undefined;
      void this.reread();
    }, 80);
  }

  // A turn waiting for approval sends no further events. After one failed
  // read, its card would stay out of sight, so keep trying while connected.
  private async reread() {
    try {
      await this.refresh();
      this.rereadDelay = 500;
    } catch (err) {
      this.rereadError = this.error = reason(err);
      this.render();
      if (this.disposed || this.rereadTimer) return;
      this.rereadTimer = setTimeout(() => {
        this.rereadTimer = undefined;
        this.schedule();
      }, this.rereadDelay);
      this.rereadDelay = Math.min(this.rereadDelay * 2, 8000);
    }
  }

  /** Explains a failed turn. A message that never started goes back to the user. */
  private notRun(why: string) {
    this.failure = why;
    if (this.waiting) this.giveBack(this.waiting.text, 'agent', this.waiting.tags);
    this.waiting = undefined;
    this.pauseQueue('这一轮没有正常结束，排队消息已暂停。请核对后继续。');
    this.render();
  }

  private giveBack(
    text: string,
    mode: 'agent' | 'work',
    tags?: ComposerTag[],
    sessionId?: string,
    workDraft = this.work?.draftSlot,
  ) {
    const returned = {
      id: ++this.unsentCount,
      mode,
      workDraft: mode === 'work' ? workDraft : undefined,
      text,
      ...(tags?.length ? { tags } : {}),
    };
    if (mode === 'agent' && sessionId && sessionId !== this.snapshot?.session_id) {
      const saved = this.states.get(sessionId);
      if (saved) saved.unsent = returned;
      else {
        // The panel can retain a return for an inactive conversation without changing its visible draft.
        void this.view?.webview.postMessage({
          action: 'returnDraft',
          scope: this.scope,
          conversationId: sessionId,
          ...returned,
        });
      }
    } else this.unsent = returned;
    this.render();
  }

  private async captureBaseline(host: Host, session: string): Promise<Baseline | undefined> {
    const start = await this.review?.baseline(session).catch(() => undefined);
    for (const doc of vscode.workspace.textDocuments) {
      if (!doc.isDirty || doc.uri.scheme !== 'file') continue;
      const path = projectPath(host.root, doc.fileName);
      if (path) start?.exclusions.add(path);
    }
    return start;
  }

  private clearPending(start: Baseline | undefined) {
    if (this.pending === start) this.pending = undefined;
  }

  // 非模态询问上次中断任务的处理方式；切会话后旧弹窗不再执行，冲突时不盲重试。
  private notifyInterruption(view: Snapshot) {
    const interruption = view.interruption;
    if (!interruption || this.disposed) return;
    const key = view.session_id + ':' + interruption.last_message;
    if (this.notifiedInterruption === key) return;
    this.notifiedInterruption = key;
    void this.runRecoverPrompt(view, interruption);
  }

  private async runRecoverPrompt(view: Snapshot, interruption: Interruption) {
    const picked = await vscode.window.showInformationMessage(
      '上次任务意外中断，要如何处理？',
      '继续',
      '重新来',
      '不用了',
    );
    if (!picked || this.disposed || this.snapshot?.session_id !== view.session_id) return;
    const host = this.host;
    if (!host?.ready || host !== this.host) return;
    const action = picked === '继续' ? 'continue' : picked === '重新来' ? 'restart' : 'discard';
    let start: Baseline | undefined;
    if (action === 'continue') {
      if (this.submitting || this.busy || !this.review) {
        this.refuse('当前任务还没结束，没有继续上次任务。结束后再选择恢复操作。');
        return;
      }
      this.submitting = true;
      this.render();
      start = await this.captureBaseline(host, view.session_id);
      if (
        this.disposed ||
        this.snapshot?.session_id !== view.session_id ||
        host !== this.host ||
        !host.ready
      ) {
        this.clearPending(start);
        this.submitting = false;
        this.render();
        return;
      }
      this.pending = start;
    }
    let result: RecoverResult;
    try {
      result = await host.recover(view, action, interruption);
    } catch (err) {
      this.clearPending(start);
      if (action === 'continue') this.submitting = false;
      if (err instanceof HostError && ['E_CONFLICT', 'E_SESSION_BUSY', 'E_NOT_FOUND'].includes(err.code)) {
        await this.refresh().catch(() => undefined);
        this.failure = '会话状态已变化，请重新核对后再选择恢复操作。';
        this.render();
        void vscode.window.showInformationMessage(this.failure);
      } else {
        this.error = reason(err);
        this.render();
      }
      return;
    }
    if (action === 'continue') {
      this.submitting = false;
      this.render();
    }
    if (this.disposed || this.snapshot?.session_id !== view.session_id) {
      this.clearPending(start);
      return;
    }
    if (action === 'restart') {
      this.giveBack(result.draft ?? interruption.original, 'agent');
    } else if (action === 'continue' && !start) {
      this.error = '当前无法记录轮前文件状态，请手动审查改动。';
    }
    try {
      await this.refresh();
    } catch (err) {
      this.error = reason(err);
      this.render();
    }
  }

  // The panel empties its input box as soon as the user presses send.
  private async submit(
    text: string,
    tags: ComposerTag[] = [],
    confirmSensitive = false,
    originMode = this.mode,
    sessionId = this.snapshot?.session_id,
    request?: Record<string, unknown>,
  ): Promise<boolean> {
    if (!text.trim() && !tags.some((tag) => tag.kind === 'image')) return false;
    const workDraft = this.work?.draftSlot;
    const originalDesk = request?.workEpoch === this.work?.epoch;
    let taken = false;
    try {
      taken = await this.send(text, tags, confirmSensitive, originMode, sessionId, request);
    } finally {
      if (!taken && (originMode !== 'work' || originalDesk))
        this.giveBack(text, originMode, tags, sessionId, workDraft);
    }
    return taken;
  }

  private refuse(why: string) {
    this.failure = why;
    this.render();
    return false;
  }

  private refresh(initial?: Snapshot): Promise<void> {
    const host = this.host;
    if (!host?.readable || this.disposed) return Promise.resolve();
    if (this.refreshing) {
      this.requested = true;
      if (initial) this.pendingView = initial;
      return this.refreshWait ?? Promise.resolve();
    }
    this.refreshing = true;
    const run = this.refreshLoop(initial);
    this.refreshWait = run;
    return run;
  }

  private async refreshLoop(initial?: Snapshot) {
    let next = initial;
    try {
      for (;;) {
        await this.refreshOnce(next);
        next = undefined;
        if (this.disposed || !this.requested) break;
        this.requested = false;
        next = this.pendingView;
        this.pendingView = undefined;
      }
    } finally {
      this.refreshing = false;
      this.refreshWait = undefined;
      if (this.requested) {
        this.requested = false;
        this.pendingView = undefined;
        this.schedule();
      }
    }
  }

  private async refreshOnce(initial?: Snapshot) {
    const host = this.host;
    if (!host?.readable || this.disposed) return;
    const version = host.syncVersion;
    const current = () =>
      this.host === host && host.readable && host.syncVersion === version && !this.disposed;
    const view = initial ?? (await host.snapshot());
    if (!current()) return;
    const previousSession = this.snapshot?.session_id;
    const keepActive = this.adoptSession(view);
    const switched = previousSession !== undefined && previousSession !== view.session_id;
    const cards = await host.approvals(view);
    const history = await host.history(view.session_id);
    if (!current() || this.snapshot?.session_id !== view.session_id) {
      this.requested = true;
      return;
    }
    const headers = await host.sessions().catch(() => []);
    const stats = await host.sessionStats();
    if (!current() || this.snapshot?.session_id !== view.session_id) {
      this.requested = true;
      return;
    }
    mergeHostSessions(this.store, headers, Date.now());
    this.messages = withTurnUsage(history.flatMap(asMessage));
    this.snapshot = view;
    this.stats = stats;
    this.syncSessionModel();
    this.updateActiveFile();
    await this.pollPlanning();
    if (!current()) return;
    this.checkQueueDestination();
    this.approvals = cards;
    this.terminal?.refresh();
    this.scheduleThumbnails();
    const wasBusy = this.busy;
    this.busy = Boolean(view.active_turn);
    if (this.error === this.rereadError) this.error = '';
    this.rereadError = '';
    this.lastEntry = history.at(-1)?.entry_id;
    this.checkStarted(view);
    if (!this.busy) {
      this.partial = '';
      this.tool = '';
      const start = this.pending;
      const review = this.review;
      if (start && !this.submitting && review) {
        this.pending = undefined;
        if (start.session === view.session_id) {
          const result = await review.collect(start).catch(() => undefined);
          if (!current()) return;
          if (!result) this.error = '没有读到本轮的文件改动，请手动核对。';
          if (result?.skipped) this.error = '扫描未覆盖全部文件。已列出的改动可以查看，本轮回退已停用。';
          if (result?.open) this.reviewPath = result.open;
          this.editor?.changed();
        }
      }
    }
    this.updateActiveRecord(view, history, !keepActive);
    if (this.recordOpen) await this.loadRecord();
    if (!current()) return;
    await this.persistStore();
    if (!current()) return;
    await this.persistCursor(view, current);
    if (!current()) return;
    this.sessionUncertain = false;
    this.render();
    this.notifyInterruption(view);
    if (wasBusy && !this.busy) {
      if (switched) this.pauseQueue('这一轮在你离开期间结束了，排队消息已暂停。请核对后继续。');
      else if (!this.failure && !view.interruption) void this.advanceQueue();
      else if (view.interruption) this.pauseQueue('这一轮被中断，排队消息已暂停。请核对后继续。');
    }
    void this.loadModelChoices();
  }

  // A snapshot drops events the stream has not delivered yet, and so does a
  // reconnect. The notice that a turn failed to start can be among them.
  private checkStarted(view: Snapshot) {
    const sent = this.waiting;
    if (!sent?.seq || view.watermark_seq < sent.seq) return;
    // A running turn counts too: a reconnect never announces its start again.
    if (this.lastEntry !== sent.entry) this.waiting = undefined;
    else if (view.active_turn) return;
    // Commands such as /compact need not leave an entry behind.
    else if (sent.text.startsWith('/')) this.waiting = undefined;
    else this.notRun(runFailure(undefined, false));
  }

  private async pollPlanning() {
    if (this.planningPoll) clearTimeout(this.planningPoll);
    this.planningPoll = undefined;
    const host = this.host;
    const view = this.snapshot;
    if (!host?.ready || !view?.planning || this.disposed) return;
    const version = host.syncVersion;
    const generation = this.sessionGeneration;
    try {
      const dialogs = await host.planningDialogs(view.session_id);
      if (
        this.host !== host ||
        host.syncVersion !== version ||
        this.sessionGeneration !== generation ||
        this.snapshot !== view ||
        !host.ready ||
        this.disposed
      )
        return;
      if (JSON.stringify(dialogs) !== JSON.stringify(this.planningDialogs)) {
        this.planningDialogs = dialogs;
        this.terminal?.refresh();
        this.render();
      }
    } catch {
      // Keep a pending card during a transient transport error. A successful
      // request or the reconnect handler reconciles it with Host state.
    }
    if (this.snapshot === view && (view.active_turn || this.planningDialogs.length)) {
      this.planningPoll = setTimeout(() => void this.pollPlanning(), 900);
    }
  }

  private async planning(message: Record<string, unknown>) {
    const host = this.host;
    const view = this.snapshot;
    if (this.mode !== 'agent' || !host?.ready || !view) return false;
    try {
      const updated = await planningAction(host, view, this.planningDialogs, message);
      if (updated && this.snapshot === view) this.snapshot = { ...view, planning: updated };
      this.checkQueueDestination();
      await this.pollPlanning();
      return true;
    } catch (error) {
      if (
        !(message.action === 'planningReply' && error instanceof HostError && error.code === 'E_NOT_FOUND')
      )
        throw error;
      return false;
    } finally {
      this.schedule();
    }
  }

  /** True once the Host, or the assistant in Work mode, has the message. */
  private async send(
    text: string,
    tags: ComposerTag[] = [],
    confirmSensitive = false,
    originMode = this.mode,
    sessionId = this.snapshot?.session_id,
    request?: Record<string, unknown>,
  ): Promise<boolean> {
    const host = this.host;
    if (!text.trim() && !tags.some((tag) => tag.kind === 'image')) return false;
    if (this.switching || this.sessionUncertain) return this.refuse('正在确认当前对话，消息没有发出。');
    if (
      originMode !== this.mode ||
      (originMode === 'agent' && (!sessionId || this.snapshot?.session_id !== sessionId))
    )
      return this.refuse('对话已切换，消息没有发出；请回到原对话核对草稿。');
    this.error = '';
    this.failure = '';
    this.fallbackNotice = '';
    this.composerNotice = '';
    this.unsent = undefined;
    if (!host?.ready) return this.refuse('还没连上 Host，消息没有发出。连上后再发一次。');
    if (text.length > 32000) return this.refuse('消息超过 32000 个字符，没有发出。请分成几条发。');
    if (this.mode === 'work') {
      if (tags.length) return this.refuse('Work 模式暂不支持引用和图片，请切回 Agent 模式再发。');
      const selected = () =>
        request?.mode === 'work' &&
        this.mode === 'work' &&
        this.isCurrentWorkRow(request.scope, request.selection, request.workEpoch);
      if (!selected() || !(await this.verifyWorkTarget(request?.workEpoch)) || !selected())
        return this.refuse('管家已切换或还没有连上，消息没有发出。');
      return (await this.work?.send(text.trim())) === true;
    }
    if (/^\/plan(?:\s|$)/.test(text.trim()) && this.snapshot?.planning) {
      const action = { '/plan': 'enter', '/plan off': 'leave' }[text.trim()];
      if (!action) return this.refuse('使用顶部计划控件查看、编辑或批准计划。');
      await this.planning({ action: 'planningMode', value: action });
      return true;
    }
    const sensitive = tags.find((tag) => tag.path && isSensitivePath(tag.path));
    if (sensitive && !confirmSensitive)
      return this.refuse('引用里包含疑似密钥文件（' + sensitive.path + '），请确认后再发送。');
    const composed = composePrompt(text, tags, (path) => this.readProjectFile(path));
    if (!composed.ok) return this.refuse(composed.error);
    if (this.submitting || this.busy || !this.review)
      return this.refuse('当前任务还没结束，消息没有发出。结束后再发一次。');
    if (tags.some((tag) => tag.kind === 'image') && !this.imageCapable()) {
      this.composerNotice = this.visionNotice();
      this.render();
      return false;
    }
    this.submitting = true;
    this.render();
    let sent: Waiting | undefined;
    try {
      const view = await host.snapshot();
      if (
        this.switching ||
        this.sessionUncertain ||
        view.session_id !== sessionId ||
        this.snapshot?.session_id !== sessionId
      )
        return this.refuse('对话已切换，消息没有发出；请回到原对话核对草稿。');
      const start = await this.captureBaseline(host, view.session_id);
      if (this.switching || this.sessionUncertain || this.snapshot?.session_id !== sessionId)
        return this.refuse('对话已切换，消息没有发出；请回到原对话核对草稿。');
      this.pending = start;
      // The turn can start or fail before this request returns.
      this.waiting = sent = { text: text.trim(), entry: this.lastEntry, ...(tags.length ? { tags } : {}) };
      sent.seq = (await host.prompt(view, composed.text, composed.attachments)).accepted_seq;
      if (this.snapshot?.session_id === sessionId) this.busy = true;
      else {
        const saved = sessionId ? this.states.get(sessionId) : undefined;
        if (saved) saved.busy = true;
      }
      this.recordSent(view.session_id, text.trim());
      if (!start) this.error = '当前无法记录轮前文件状态，请手动审查改动。';
      return true;
    } catch (err) {
      // Only the reply was lost. The turn's events already told what became of it.
      const saved = sessionId ? this.states.get(sessionId) : undefined;
      const current = this.snapshot?.session_id === sessionId;
      if (sent && (current ? this.waiting : saved?.waiting) !== sent && !(err instanceof HostError)) {
        if (current) this.busy = true;
        else if (saved) saved.busy = true;
        return true;
      }
      if (current) {
        this.pending = undefined;
        this.waiting = undefined;
      } else if (saved) {
        saved.pending = undefined;
        saved.waiting = undefined;
      }
      return this.refuse(
        err instanceof HostError
          ? '消息没有发出。' + err.message
          : '没有收到 Host 的确认，消息可能没有发出。请先看对话里有没有开始处理，再决定要不要重发。',
      );
    } finally {
      this.submitting = false;
      this.render();
      this.schedule();
    }
  }

  private readProjectFile(path: string): string | undefined {
    const root = this.host?.root;
    if (!root) return undefined;
    try {
      const base = realpathSync(root);
      const real = realpathSync(join(root, path));
      if (real !== base && !real.startsWith(base + sep)) return undefined;
      return readFileSync(real, 'utf8');
    } catch {
      return undefined;
    }
  }

  private recordSent(sessionId: string, text: string) {
    const list = this.sentHistory.get(sessionId) ?? [];
    if (list.at(-1) !== text) list.push(text);
    if (list.length > 20) list.splice(0, list.length - 20);
    this.sentHistory.set(sessionId, list);
  }

  private changeMode(mode: 'agent' | 'work') {
    if (mode !== this.mode) {
      this.cancelCandidates();
      this.modeRevision++;
    }
    this.mode = mode;
  }

  private queueRevision(): string {
    return [
      this.scope,
      this.panel.selectionRevision,
      this.modeRevision,
      this.sessionGeneration,
      this.host?.syncVersion,
    ].join('/');
  }

  private queueKey(): string {
    return this.snapshot?.session_id ?? '';
  }

  private queueDestination(): QueueDestination {
    const model = this.sessionModel?.model;
    return {
      model: model ? model.provider + '/' + model.id : '',
      planning: this.snapshot?.planning?.mode ?? '',
    };
  }

  private destinationChanged(was: QueueDestination, now: QueueDestination): boolean {
    if (was.model && now.model && was.model !== now.model) return true;
    if (was.planning && now.planning && was.planning !== now.planning) return true;
    return false;
  }

  private checkQueueDestination(): void {
    const key = this.queueKey();
    const list = this.queues.get(key);
    if (!list?.length) return;
    if (this.destinationChanged(list[0].destination, this.queueDestination()))
      this.pauseQueue('对话、模型或计划模式已改变。请取回消息，核对后再发送。');
  }

  private queueState(): { id: number; text: string; images?: number }[] {
    return (this.queues.get(this.queueKey()) ?? []).map((item) => {
      const images = item.tags?.filter((tag) => tag.kind === 'image').length ?? 0;
      return { id: item.id, text: item.text, ...(images ? { images } : {}) };
    });
  }

  private returnAgentQueue(text: string, tags: ComposerTag[], session: string) {
    const previous = this.returnedQueues.get(session);
    const draft = {
      id: ++this.unsentCount,
      mode: 'agent' as const,
      text: previous ? previous.text + '\n\n' + text : text,
      tags: [...(previous?.tags ?? []), ...tags],
    };
    this.returnedQueues.set(session, draft);
    if (session !== this.snapshot?.session_id) {
      const saved = this.states.get(session);
      if (saved && saved.unsent?.mode !== 'work') saved.unsent = draft;
    }
    this.render();
  }

  private enqueue(text: string, tags: ComposerTag[]) {
    if (!this.snapshot) {
      this.composerNotice = '还没有连上会话，排队没有加入。消息已放回输入框。';
      this.giveBack(text, 'agent', tags);
      return;
    }
    if (!text.trim() && !tags.some((tag) => tag.kind === 'image')) return;
    const key = this.queueKey();
    const list = this.queues.get(key) ?? [];
    if (list.length >= 16) {
      this.composerNotice = '排队已满（最多 16 条）。消息已放回输入框。';
      this.giveBack(text, 'agent', tags);
      return;
    }
    const paused = this.queuePaused.has(key);
    const wasEmpty = list.length === 0;
    list.push({
      id: ++this.queueSeq,
      text: text.trim(),
      ...(tags.length ? { tags } : {}),
      destination: this.queueDestination(),
    });
    this.queues.set(key, list);
    if (paused) {
      this.composerNotice = '已加入排队；队列处于暂停，请核对后继续。';
      this.render();
      return;
    }
    if (!wasEmpty) {
      this.render();
      return;
    }
    this.composerNotice = '';
    this.render();
    if (!this.busy && !this.submitting) void this.advanceQueue();
  }

  private currentQueue(m: Record<string, unknown>): boolean {
    return (
      this.webviewIsReady() &&
      this.mode === 'agent' &&
      m.mode === 'agent' &&
      !this.switching &&
      !this.sessionUncertain &&
      this.host?.ready === true &&
      !!this.snapshot &&
      m.conversationId === this.snapshot.session_id &&
      m.queueRevision === this.queueRevision()
    );
  }

  private async queueEdit(id: number) {
    const view = this.view;
    const key = this.queueKey();
    const list = this.queues.get(key);
    const item = list?.find((entry) => entry.id === id);
    if (!view || !list || !item || this.editingQueues.has(key)) return;
    const revision = this.queueRevision();
    this.editingQueues.add(key);
    try {
      const delivered = await view.webview.postMessage({
        action: 'queueEdit',
        scope: this.scope,
        mode: 'agent',
        conversationId: key,
        queueRevision: revision,
        id: ++this.unsentCount,
        text: item.text,
        tags: item.tags ?? [],
      });
      if (delivered === false || this.panel.view !== view) return;
      if (this.queues.get(key) !== list) return;
      const index = list.indexOf(item);
      if (index < 0) return;
      list.splice(index, 1);
      if (!list.length) this.queues.delete(key);
      if (this.queueKey() === key && this.queueRevision() === revision) this.composerNotice = '';
    } finally {
      this.editingQueues.delete(key);
      const current = this.selected && this.queueKey() === key && this.queueRevision() === revision;
      if (this.queues.get(key)?.length && !this.queuePaused.has(key)) {
        if (this.queues.get(key)?.includes(item))
          this.queuePaused.set(key, '编辑器未收到排队消息，请重新编辑或继续排队。');
        else if (!current) this.queuePaused.set(key, '编辑期间切换了对话或入口，请核对后继续排队。');
      }
      this.render();
      if (current) void this.advanceQueue();
    }
  }

  private queueDelete(id: number) {
    const key = this.queueKey();
    const list = this.queues.get(key) ?? [];
    const index = list.findIndex((item) => item.id === id);
    if (index < 0) return;
    list.splice(index, 1);
    if (!list.length) this.queues.delete(key);
    this.render();
  }

  private queueMove(id: number, delta: number) {
    const list = this.queues.get(this.queueKey()) ?? [];
    const index = list.findIndex((item) => item.id === id);
    const next = index + delta;
    if (index < 0 || next < 0 || next >= list.length) return;
    [list[index], list[next]] = [list[next], list[index]];
    this.render();
  }

  private queueResume() {
    const key = this.queueKey();
    const list = this.queues.get(key);
    if (!list?.length) return;
    if (this.destinationChanged(list[0].destination, this.queueDestination())) {
      this.pauseQueue('对话、模型或计划模式已改变。请取回消息，核对后再发送。');
      return;
    }
    this.queuePaused.delete(key);
    this.composerNotice = '';
    this.render();
    if (!this.busy && !this.submitting) void this.advanceQueue();
  }

  private pauseQueue(why: string) {
    const key = this.queueKey();
    if (!this.queues.get(key)?.length) return;
    this.queuePaused.set(key, why);
    this.composerNotice = why;
    this.render();
  }

  private async advanceQueue(): Promise<void> {
    if (this.switching || this.sessionUncertain) return;
    if (this.queueAdvancing || this.disposed || this.mode !== 'agent' || !this.host?.ready) return;
    const key = this.queueKey();
    const list = this.queues.get(key);
    if (!list?.length || this.queuePaused.has(key) || this.editingQueues.has(key)) return;
    if (this.busy || this.submitting) return;
    if (this.destinationChanged(list[0].destination, this.queueDestination())) {
      this.pauseQueue('对话、模型或计划模式已改变。请取回消息，核对后再发送。');
      return;
    }
    this.queueAdvancing = true;
    try {
      const next = list.shift();
      if (!list.length) this.queues.delete(key);
      this.render();
      if (next) {
        const taken = await this.submit(next.text, next.tags ?? []);
        if (!taken) this.pauseQueue('排队消息没有发出，排队已暂停。请核对后继续。');
      }
    } finally {
      this.queueAdvancing = false;
    }
  }

  private async steer(text: string, tags: ComposerTag[], confirmSensitive = false): Promise<void> {
    const host = this.host;
    const view = this.snapshot;
    if (!text.trim() && !tags.some((tag) => tag.kind === 'image')) return;
    this.composerNotice = '';
    if (this.mode !== 'agent') {
      this.composerNotice = 'Work 模式暂不支持插话，消息已放回输入框。';
      this.giveBack(text, this.mode, tags);
      return;
    }
    if (!host?.ready || !view?.active_turn) {
      this.composerNotice = '当前没有正在执行的轮次，插话没有发出。消息已放回输入框。';
      this.giveBack(text, 'agent', tags);
      return;
    }
    if (tags.some((tag) => tag.kind === 'image')) {
      this.composerNotice = '插话不支持图片，图片可以等这一轮结束后再发。消息已放回输入框。';
      this.giveBack(text, 'agent', tags);
      return;
    }
    const sensitive = tags.find((tag) => tag.path && isSensitivePath(tag.path));
    if (sensitive && !confirmSensitive) {
      this.composerNotice = '引用里包含疑似密钥文件（' + sensitive.path + '），请确认后再发送。';
      this.giveBack(text, 'agent', tags);
      return;
    }
    const composed = composePrompt(text, tags, (path) => this.readProjectFile(path));
    if (!composed.ok) {
      this.composerNotice = composed.error;
      this.giveBack(text, 'agent', tags);
      return;
    }
    try {
      const result = await host.steer(
        view.session_id,
        composed.text,
        view.active_turn.turn_id,
        view.active_turn.conversation_scope,
      );
      this.composerNotice = result.queued ? '已加入当前任务的下一步。' : '已插话。';
      this.error = '';
      this.failure = '';
      this.recordSent(view.session_id, text.trim());
      this.render();
    } catch (err) {
      this.composerNotice = '';
      this.giveBack(text, 'agent', tags);
      this.failure =
        err instanceof HostError && err.code === 'E_CONFLICT'
          ? '这一轮已经结束，插话没有发出。消息已放回输入框，请重新发送。'
          : '插话没有发出。' + reason(err);
      this.render();
    }
  }

  private async switchSessionModel(provider: string, id: string): Promise<void> {
    if (this.busy || this.submitting) {
      this.modelSwitchError = '当前仍有任务正在处理，模型未切换。';
      this.render();
      return;
    }
    await this.performModelSwitch({ provider, id }, false);
  }

  private async loadModelChoices(): Promise<void> {
    const host = this.host;
    if (!host?.ready || this.disposed) return;
    const version = host.syncVersion;
    if (this.modelChoicesSource?.host === host && this.modelChoicesSource.version === version) return;
    this.modelChoicesSource = { host, version };
    const current = () =>
      !this.disposed && this.host === host && host.ready && host.syncVersion === version;
    try {
      const models = await host.models();
      if (!current()) return;
      this.modelChoices = models.map((model) => ({
        provider: model.provider,
        id: model.id,
        label: model.label,
      }));
      this.render();
    } catch {
      if (!current()) return;
      this.modelChoices = [];
      this.modelChoicesSource = undefined;
    }
  }

  private updateActiveFile(): void {
    const host = this.host;
    const document = vscode.window.activeTextEditor?.document;
    let next: string | undefined;
    if (host && document && document.uri?.scheme === 'file') {
      next = projectPath(host.root, document.fileName) || undefined;
    }
    if (next !== this.activeFile) {
      this.activeFile = next;
      this.render();
    }
  }

  async addSelection(): Promise<void> {
    const editor = vscode.window.activeTextEditor;
    const document = editor?.document;
    if (!editor || !document) return;
    if (document.uri.scheme !== 'file') {
      void vscode.window.showInformationMessage('只能引用本地工作区内的文件。');
      return;
    }
    const root = this.host?.root ?? this.root;
    const path = projectPath(root, document.fileName);
    if (!path) {
      void vscode.window.showInformationMessage('只能引用当前工作区内的文件。');
      return;
    }
    const selection = editor.selection;
    const start = selection.start.line + 1;
    let end = selection.end.line + 1;
    if (selection.end.character === 0 && selection.end.line > selection.start.line)
      end = selection.end.line;
    const content = this.readProjectFile(path);
    const chars = content
      ? content
          .split(/\r?\n/)
          .slice(start - 1, end)
          .join('\n').length
      : undefined;
    const tag: ComposerTag = {
      id: 'selection:' + path + ':' + start + '-' + end,
      kind: 'selection',
      label: path + ':' + start + '-' + end,
      path,
      start,
      end,
      ...(chars !== undefined ? { chars } : {}),
    };
    if (!this.webviewIsReady()) {
      this.pendingSelection = tag;
      await vscode.commands.executeCommand('kiana.chat.focus');
      if (!this.webviewIsReady()) return;
      if (this.pendingSelection === tag) this.pendingSelection = undefined;
    }
    void this.view?.webview.postMessage({ action: 'addTag', scope: this.scope, tag, focus: true });
    this.view?.show?.(true);
  }

  private cancelCandidates() {
    const request = this.candidateRequest;
    this.candidateRequest = undefined;
    request?.source.cancel();
    request?.source.dispose();
  }

  private async candidateFiles(token: vscode.CancellationToken, live: () => boolean): Promise<string[]> {
    if (this.candidateCache && Date.now() - this.candidateCache.at < 30_000)
      return this.candidateCache.paths;
    const revision = this.candidateFilesRevision;
    const uris = await vscode.workspace.findFiles('**/*', undefined, undefined, token);
    if (!live() || revision !== this.candidateFilesRevision) return [];
    const paths: string[] = [];
    if (Array.isArray(uris)) {
      for (const uri of uris) {
        const path = projectPath(this.host?.root ?? this.root, uri.fsPath);
        if (path) paths.push(path);
      }
    }
    this.candidateCache = { at: Date.now(), paths };
    return paths;
  }

  async gitStatus() {
    const host = this.host;
    if (!host?.ready || !this.selected) return;
    const selection = this.panel.selectionRevision;
    const version = host.syncVersion;
    const live = () =>
      this.selected &&
      this.host === host &&
      host.ready &&
      host.syncVersion === version &&
      this.panel.selectionRevision === selection;
    const status = await host.project<{
      changelists: { label: string; files: { path: string; status: string }[] }[];
      submodules?: {
        path: string;
        pointer_changed: boolean;
        tracked_modified: boolean;
        untracked: boolean;
        scope: string;
      }[];
    }>('git/status?submodules=1');
    if (!live()) return;
    const subpaths = new Set((status.submodules ?? []).map((sub) => sub.path));
    const items = status.changelists.flatMap((group) =>
      group.files.map((file) => ({
        label: file.path,
        description: `${group.label} · ${file.status}`,
        path: file.path,
      })),
    );
    for (const sub of status.submodules ?? []) {
      const flags = [
        sub.pointer_changed && '指针变更',
        sub.tracked_modified && '内部修改',
        sub.untracked && '内部未跟踪',
      ].filter(Boolean);
      const contents = flags.join('、') || (sub.scope === 'checked' ? '内部干净' : '无已报告变更');
      const scope = sub.scope === 'checked' ? '已检查' : '内部检查范围未知';
      items.push({ label: sub.path, description: `子模块 · ${contents} · ${scope}`, path: sub.path });
    }
    const picked = await vscode.window.showQuickPick(items, {
      title: `Git 状态（只读） · ${this.name}`,
      placeHolder: items.length ? '选择文件或打开子模块' : '没有已报告的变更',
    });
    if (!picked || !live()) return;
    const target = vscode.Uri.file(join(this.root, picked.path));
    await vscode.commands.executeCommand(
      subpaths.has(picked.path) ? 'vscode.openFolder' : 'vscode.open',
      target,
      ...(subpaths.has(picked.path) ? [true] : []),
    );
  }

  private async candidates(m: Record<string, unknown>): Promise<void> {
    const view = this.view;
    const host = this.host;
    if (!view || !host || !vscode.workspace.isTrusted || !this.currentQueue(m)) return;
    const seq = typeof m.seq === 'number' ? m.seq : 0;
    const query = isText(m.query) ? m.query.trim().toLowerCase() : '';
    this.cancelCandidates();
    const cancel = new vscode.CancellationTokenSource();
    this.candidateRequest = { seq, source: cancel };
    const live = () =>
      this.candidateRequest?.source === cancel &&
      !cancel.token.isCancellationRequested &&
      vscode.workspace.isTrusted &&
      this.view === view &&
      view.visible !== false &&
      this.host === host &&
      this.currentQueue(m);
    const items: CandidateItem[] = [];
    // 同一序号只追加候选，已发送的前缀和选中位置保持不变。
    let published = -1;
    const publish = (final = false) => {
      if (!live() || items.length === published || (!final && !items.length)) return;
      published = items.length;
      void view.webview.postMessage({ action: 'candidates', scope: this.scope, seq, items: items.slice() });
    };
    const limits: Record<string, number> = {
      current: 1,
      file: 30,
      folder: 10,
      symbol: 20,
      diagnostic: 20,
      diff: 20,
      history: 10,
    };
    const counts = new Map<string, number>();
    const add = (item: CandidateItem) => {
      const count = counts.get(item.kind) ?? 0;
      if (count >= (limits[item.kind] ?? 0)) return;
      counts.set(item.kind, count + 1);
      items.push(item);
    };
    try {
      if (this.activeFile && this.activeFile.toLowerCase().includes(query))
        add({
          kind: 'current',
          label: this.activeFile,
          token: '@' + this.activeFile,
          path: this.activeFile,
        });
      if (!live()) return;
      publish();
      const paths = await this.candidateFiles(cancel.token, live);
      if (!live()) return;
      const scored = paths
        .filter((path) => path.toLowerCase().includes(query))
        .map((path) => {
          const lower = path.toLowerCase();
          const base = lower.slice(lower.lastIndexOf('/') + 1);
          return { path, rank: base.startsWith(query) ? 0 : lower.startsWith(query) ? 1 : 2 };
        })
        .sort((a, b) => a.rank - b.rank || a.path.length - b.path.length || a.path.localeCompare(b.path));
      for (const item of scored.slice(0, 30))
        add({ kind: 'file', label: item.path, token: '@' + item.path, path: item.path });
      const dirs = new Set<string>();
      for (const item of scored) {
        const index = item.path.lastIndexOf('/');
        if (index > 0) dirs.add(item.path.slice(0, index));
      }
      for (const dir of [...dirs].slice(0, 10))
        add({ kind: 'folder', label: dir + '/', token: '@' + dir + '/', path: dir });
    } catch {
      // 搜索不可用时少给候选，不影响输入。
    }
    if (!live()) return;
    publish();
    try {
      const symbols = await vscode.commands.executeCommand<unknown>(
        'vscode.executeWorkspaceSymbolProvider',
        query,
      );
      if (!live()) return;
      if (Array.isArray(symbols)) {
        for (const symbol of symbols.slice(0, 20)) {
          const info = symbol as {
            name?: string;
            location?: { uri?: { fsPath?: string }; range?: { start?: { line?: number } } };
          };
          const path = info.location?.uri?.fsPath
            ? projectPath(this.host?.root ?? this.root, info.location.uri.fsPath)
            : '';
          const line = (info.location?.range?.start?.line ?? 0) + 1;
          if (path)
            add({
              kind: 'symbol',
              label: (info.name ?? path) + ' · ' + path + ':' + line,
              token: '@' + path + ':' + line,
              path,
              line,
            });
        }
      }
    } catch {
      // 符号搜索不可用。
    }
    if (!live()) return;
    try {
      const diagnostics = vscode.languages.getDiagnostics();
      if (Array.isArray(diagnostics)) {
        for (const [uri, list] of diagnostics) {
          const path = projectPath(this.host?.root ?? this.root, uri.fsPath);
          if (!path || !Array.isArray(list)) continue;
          for (const diagnostic of list) {
            if ((diagnostic.severity ?? 2) > 1) continue;
            const line = diagnostic.range.start.line + 1;
            const text = (diagnostic.message ?? '').slice(0, 80);
            if (!path.toLowerCase().includes(query) && !text.toLowerCase().includes(query)) continue;
            add({
              kind: 'diagnostic',
              label: path + ':' + line + ' ' + text,
              token: '@' + path + ':' + line,
              path,
              line,
              text,
            });
          }
        }
      }
    } catch {
      // 诊断不可用。
    }
    if (!live()) return;
    publish();
    try {
      const status = await host.project<{ changelists?: { files?: { path?: string }[] }[] }>('git/status');
      if (!live()) return;
      const files = (status?.changelists ?? []).flatMap((list) => list.files ?? []);
      for (const file of files.slice(0, 20)) {
        const path = file.path ?? '';
        if (path && path.toLowerCase().includes(query))
          add({ kind: 'diff', label: path, token: '@' + path, path });
      }
    } catch {
      // 改动列表不可用。
    }
    if (!live()) return;
    for (const message of this.messages
      .filter((row) => row.role === 'user')
      .slice(-20)
      .reverse()) {
      if (query && !message.text.toLowerCase().includes(query)) continue;
      add({ kind: 'history', label: message.text.slice(0, 80), text: message.text });
    }
    publish(true);
  }

  private async decide(card: Approval, allow: boolean) {
    try {
      if (!this.host || this.switching || this.sessionUncertain || !this.approvals.includes(card))
        throw new HostError('E_CONFLICT');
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
    const selection = this.panel.selectionRevision;
    const epoch = work.epoch;
    if (!epoch) return;
    const choice = work.decisions(ticket)[index];
    if (
      !choice ||
      !(await work.verify(epoch)) ||
      this.mode !== 'work' ||
      !this.isCurrentWorkRow(this.scope, selection, epoch)
    )
      return;
    const ok = await vscode.window.showWarningMessage(
      choice.label,
      { modal: true, detail: choice.detail },
      '确认',
    );
    if (
      ok === '确认' &&
      (await work.verify(epoch)) &&
      this.mode === 'work' &&
      this.isCurrentWorkRow(this.scope, selection, epoch)
    )
      await work.decide(choice, epoch);
  }

  async verifyWorkTarget(epoch: unknown) {
    return (await this.work?.verify(epoch)) === true;
  }

  async openWorkDesk(scope: unknown, selection: unknown, epoch: unknown, focus: () => unknown) {
    const current = () => this.isCurrentWorkRow(scope, selection, epoch);
    if (!current()) return false;
    await focus();
    if (!current() || !(await this.verifyWorkTarget(epoch)) || !current()) return false;
    this.changeMode('work');
    this.recordOpen = false;
    this.render();
    return true;
  }

  isCurrentWorkRow(scope: unknown, selection: unknown, epoch: unknown) {
    return (
      this.workVisible &&
      this.scope === scope &&
      this.panel.selectionRevision === selection &&
      this.work?.matchesDestination(epoch) === true
    );
  }

  focusWorkTicket(taskId: string) {
    const ticket = this.work?.tickets.find((item) => item.taskId === taskId);
    if (!ticket || !this.workVisible) return;
    this.changeMode('work');
    this.recordOpen = false;
    this.view?.show?.(true);
    this.work?.show(true);
    this.render();
    void this.view?.webview.postMessage({
      action: 'focusWorkTicket',
      workEpoch: this.work?.epoch,
      scope: this.scope,
      id: taskId,
    });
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
        description: '打开 IDE 上游设置',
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
        await this.view?.webview.postMessage({ action: 'configureProvider', scope: this.scope });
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
    if (
      !this.selected ||
      confirm !== '保存' ||
      this.busy ||
      this.submitting ||
      (await host.snapshot()).active_turn
    )
      return;
    this.active = await host.selectModel(provider, model, thinking);
    this.settings = await host.settings();
    this.previousSessionModel = undefined;
    this.scheduleSessionModelSync();
    this.error = '';
    this.render();
  }

  private syncSessionModel(): void {
    const view = this.snapshot;
    if (!view) return;
    const sid = view.session_id;
    const host = this.host;
    if (sid !== this.modelSessionId || host !== this.modelHost) {
      this.modelSessionId = sid;
      this.modelHost = host;
      this.sessionModel = undefined;
      this.previousSessionModel = undefined;
      this.modelSwitchError = '';
      this.thumbnails.clear();
      this.thumbnailNotes.clear();
      this.thumbnailInflight.clear();
      this.thumbnailRequested.clear();
      this.thumbnailEvicted.clear();
    }
    // 每个会话都要知道当前模型的能力（能否看图片、下拉里选中哪个）。
    this.scheduleSessionModelSync();
    this.scheduleThumbnails();
  }

  private scheduleSessionModelSync(): void {
    if (this.disposed || !this.host?.ready || !this.modelSessionId) return;
    const host = this.host;
    const sessionId = this.modelSessionId;
    const version = host.syncVersion;
    const pending = this.modelRpcInflight;
    if (pending?.host === host && pending.version === version && pending.sessionId === sessionId) {
      pending.again = true;
      return;
    }
    // A slow response from an earlier subscription must not block this one.
    const entry = { host, version, sessionId, again: false, done: Promise.resolve() };
    this.modelRpcInflight = entry;
    entry.done = this.fetchSessionModelLoop(entry).finally(() => {
      if (this.modelRpcInflight === entry) this.modelRpcInflight = undefined;
    });
  }

  private async fetchSessionModelLoop(entry: ModelRequest): Promise<void> {
    const current = () =>
      !this.disposed &&
      this.modelRpcInflight === entry &&
      this.host === entry.host &&
      entry.host.ready &&
      entry.host.syncVersion === entry.version &&
      this.modelSessionId === entry.sessionId &&
      this.snapshot?.session_id === entry.sessionId;
    do {
      entry.again = false;
      if (!current()) break;
      try {
        const res = await entry.host.sessionModel(entry.sessionId);
        if (current() && !entry.again) {
          this.sessionModel = res;
          this.render();
          this.scheduleThumbnails();
          this.checkQueueDestination();
        }
      } catch {
        // Background model lookup failure stays out of modelSwitchError and state.error.
      }
    } while (entry.again && !this.disposed);
  }

  private visionAvailableFlag(): boolean {
    const sm = this.sessionModel;
    return !!sm?.model && !sm.model.input?.includes('image') && (sm.visionModels?.length ?? 0) > 0;
  }

  private hasVisionModels(): boolean {
    return (this.sessionModel?.visionModels?.length ?? 0) > 0;
  }

  private imageCapable(): boolean {
    return this.sessionModel?.model?.input?.includes('image') ?? false;
  }

  private visionNotice(): string {
    return this.hasVisionModels()
      ? '当前模型看不到图片，可以先点「换一个能看图的模型」再发。'
      : '当前模型看不到图片，且没有可用的图片模型，请先在设置中配置支持图片的模型。';
  }

  private decoratedMessages(): Message[] {
    if (!this.messages.some((row) => row.images?.length)) return this.messages;
    const info = this.sessionModel?.model;
    const textOnly = !!info && !info.input?.includes('image');
    const canSwitch = this.visionAvailableFlag();
    return this.messages.map((row) => {
      if (!row.images?.length) return row;
      const images = row.images.map((im) => {
        const key = im.entryId + ':' + im.blockIndex;
        const dataUrl = this.thumbnails.get(key);
        const evictedNote = this.thumbnailEvicted.has(key)
          ? '图片预览已超出缓存上限，暂不显示，原图仍保留在会话中。'
          : undefined;
        const note = this.thumbnailNotes.get(key) || evictedNote;
        return {
          entryId: im.entryId,
          blockIndex: im.blockIndex,
          ...(dataUrl ? { dataUrl } : {}),
          ...(note ? { note } : dataUrl ? {} : { note: '图片预览加载中…' }),
        };
      });
      return {
        ...row,
        images,
        ...(textOnly ? { imageNotice: '当前模型看不到这张图' } : {}),
        canSwitchVision: textOnly && canSwitch,
      };
    });
  }

  private scheduleThumbnails(): void {
    if (this.disposed || this.thumbnailRunning || !this.host?.ready || !this.modelSessionId) return;
    const batchItems: { entryId: string; blockIndex: number }[] = [];
    const seen = new Set<string>();
    for (const row of this.messages) {
      for (const im of row.images ?? []) {
        const key = im.entryId + ':' + im.blockIndex;
        if (seen.has(key)) continue;
        seen.add(key);
        if (
          this.thumbnails.has(key) ||
          this.thumbnailNotes.has(key) ||
          this.thumbnailInflight.has(key) ||
          this.thumbnailRequested.has(key)
        )
          continue;
        this.thumbnailInflight.add(key);
        this.thumbnailRequested.add(key);
        batchItems.push({ entryId: im.entryId, blockIndex: im.blockIndex });
        if (batchItems.length >= 32) break;
      }
      if (batchItems.length >= 32) break;
    }
    if (batchItems.length === 0) return;
    this.thumbnailRunning = true;
    void (async () => {
      let updated = false;
      try {
        for (let i = 0; i < batchItems.length; i += 4) {
          if (this.disposed) break;
          const slice = batchItems.slice(i, i + 4);
          await Promise.all(
            slice.map(async (t) => {
              const host = this.host;
              const sid = this.modelSessionId;
              const key = t.entryId + ':' + t.blockIndex;
              try {
                if (host?.ready && sid) {
                  const res = await host.imagePreview(sid, t.entryId, t.blockIndex);
                  if (!this.disposed && this.host === host && this.modelSessionId === sid) {
                    if (res.status === 'ok' && typeof res.dataUrl === 'string') {
                      if (this.thumbnails.size >= 64) {
                        const first = this.thumbnails.keys().next().value;
                        if (first !== undefined) {
                          this.thumbnails.delete(first);
                          this.thumbnailEvicted.add(first);
                        }
                      }
                      this.thumbnails.set(key, res.dataUrl);
                      this.thumbnailNotes.delete(key);
                      this.thumbnailEvicted.delete(key);
                      updated = true;
                    } else {
                      if (this.thumbnailNotes.size >= 64) {
                        const first = this.thumbnailNotes.keys().next().value;
                        if (first !== undefined) {
                          this.thumbnailNotes.delete(first);
                          this.thumbnailEvicted.add(first);
                        }
                      }
                      this.thumbnailNotes.set(key, res.reason || '图片预览暂不可用，原图仍保留在会话中。');
                      this.thumbnailEvicted.delete(key);
                      updated = true;
                    }
                  }
                }
              } catch {
                if (!this.disposed && this.host === host && this.modelSessionId === sid) {
                  this.thumbnailNotes.set(key, '图片预览暂不可用，原图仍保留在会话中。');
                  updated = true;
                }
              } finally {
                this.thumbnailInflight.delete(key);
              }
            }),
          );
        }
      } finally {
        this.thumbnailRunning = false;
      }
      if (!this.disposed && updated) {
        this.render();
        this.scheduleThumbnails();
      }
    })().catch(() => {
      this.thumbnailRunning = false;
    });
  }

  private async switchToVisionModel(): Promise<void> {
    const host = this.host;
    const sid = this.modelSessionId;
    if (this.modelSwitching || this.disposed || !host?.ready || !sid) return;
    const version = host.syncVersion;
    const current = () =>
      this.selected &&
      this.host === host &&
      host.ready &&
      host.syncVersion === version &&
      this.modelSessionId === sid;
    if (!this.sessionModel) {
      try {
        const res = await host.sessionModel(sid);
        if (current()) this.sessionModel = res;
      } catch {
        // Fall through to candidates check below.
      }
    }
    if (!current()) return;
    const candidates = this.sessionModel?.visionModels ?? [];
    if (candidates.length === 0) {
      this.modelSwitchError = '没有可用的图片模型，请先在设置中配置支持图片的模型。';
      this.render();
      return;
    }
    let target = candidates[0];
    if (candidates.length > 1) {
      const picked = await vscode.window.showQuickPick(
        candidates.map((m) => ({
          label: m.name || m.id,
          description: m.provider,
          provider: m.provider,
          id: m.id,
        })),
        { title: '换一个能看图的模型（仅当前会话）' },
      );
      if (!picked || !current()) return;
      target = candidates.find((m) => m.provider === picked.provider && m.id === picked.id) ?? {
        provider: picked.provider,
        id: picked.id,
        name: picked.label,
      };
    }
    await this.performModelSwitch({ provider: target.provider, id: target.id }, false);
  }

  private async switchBackModel(): Promise<void> {
    const prev = this.previousSessionModel;
    if (prev) await this.performModelSwitch({ provider: prev.provider, id: prev.id }, true);
  }

  private async performModelSwitch(
    target: { provider: string; id: string },
    isBack: boolean,
  ): Promise<void> {
    if (this.modelSwitching || !this.host?.ready || !this.modelSessionId || this.disposed) return;
    const host = this.host;
    const sessionId = this.modelSessionId;
    const version = host.syncVersion;
    const before = this.sessionModel?.model
      ? { provider: this.sessionModel.model.provider, id: this.sessionModel.model.id }
      : undefined;
    let switched = false;
    let uncertain = false;
    let failure = '';
    let confirmedModel: { provider: string; id: string; input: string[] } | undefined;
    let confirmedPrevious: { provider: string; id: string } | undefined;
    this.modelSwitching = true;
    this.modelSwitchError = '';
    this.render();
    try {
      const res = await host.setSessionModel(sessionId, target.provider, target.id);
      confirmedModel = res.model ?? { ...target, input: [] };
      confirmedPrevious = res.previous ? { provider: res.previous.provider, id: res.previous.id } : before;
      switched = true;
    } catch (err) {
      if (err instanceof HostError && (err.code === 'E_SESSION_BUSY' || err.code === 'E_BUSY')) {
        failure = '当前仍有任务正在处理，模型未切换。';
      } else if (err instanceof HostError && err.code !== 'E_UNAVAILABLE') {
        failure = '模型未能切换：' + err.message;
      } else {
        failure = '未能确认切换结果，请查看最新模型状态。';
        uncertain = true;
      }
    } finally {
      this.modelSwitching = false;
    }
    if (this.disposed || this.host !== host || this.modelSessionId !== sessionId) return;
    if (!host.ready || host.syncVersion !== version) {
      this.scheduleSessionModelSync();
      this.render();
      return;
    }
    if (switched) {
      this.previousSessionModel = isBack ? undefined : confirmedPrevious;
      if (confirmedModel)
        this.sessionModel = { model: confirmedModel, visionModels: this.sessionModel?.visionModels ?? [] };
      this.modelSwitchError = '';
    } else {
      this.modelSwitchError = failure;
    }
    this.render();
    this.scheduleThumbnails();
    if (switched) this.checkQueueDestination();
    if (switched || uncertain) {
      try {
        await this.refresh();
      } catch {
        // A failed post-switch refresh must not overwrite the switch outcome.
      }
      if (!this.disposed && this.host === host) this.scheduleSessionModelSync();
    }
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
    if (!this.selected || (await host.snapshot()).active_turn || this.submitting || this.work?.busy) return;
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

  openApprovals() {
    if (!this.host) return;
    const pty = (this.terminal = new ApprovalTerminal(
      () => this.approvals,
      (card, yes) => this.decide(card, yes),
      () => this.planningDialogs.find((dialog) => dialog.method === 'plan_approval')?.request_id,
      (id, yes) =>
        this.planning({
          action: 'planningReply',
          id,
          choice: yes ? 'accept_manual' : 'keep_planning',
        }).catch(() => false),
    ));
    const terminal = vscode.window.createTerminal({
      name: 'Kiana 审批 · ' + this.name,
      pty,
      isTransient: true,
    });
    this.disposables.push(terminal);
    terminal.show();
  }
  newTerminal(work: boolean) {
    if (!this.host || !vscode.workspace.isTrusted) return;
    vscode.window
      .createTerminal({
        name: work ? 'Kiana Work' : 'Kiana Agent',
        cwd: this.host.root,
        shellPath: executable(this.host.bin, 'kiana'),
        shellArgs: work ? ['work'] : [],
      })
      .show();
  }

  private environmentCwd() {
    const host = this.host;
    if (!host) return '';
    const document = vscode.window.activeTextEditor?.document;
    if (!document || document.uri.scheme !== 'file') return '';
    const path = projectPath(host.root, document.fileName);
    if (!path) return '';
    const slash = path.lastIndexOf('/');
    return slash < 0 ? '' : path.slice(0, slash);
  }

  private async refreshEnvironment() {
    const host = this.host;
    if (!host?.ready || this.disposed) return;
    const cwd = this.environmentCwd();
    const seq = ++this.environmentSeq;
    let environment: ProjectEnvironment;
    try {
      environment = await host.environment(cwd);
    } catch {
      return;
    }
    if (this.disposed || this.host !== host || seq !== this.environmentSeq) return;
    this.environment = environment;
    this.updateEnvironmentStatus();
    if (environment.selection_required) void this.askEnvironmentChoice(environment, cwd);
  }

  private updateEnvironmentStatus() {
    const item = this.environmentStatus;
    if (!item) return;
    const environment = this.environment;
    if (!this.selected || !this.host?.ready || !environment?.trusted) {
      item.hide();
      return;
    }
    const runtimes = environment.summary.filter((line) => !line.startsWith('Runtime '));
    const warnings = environment.problems;
    if (!runtimes.length && !warnings.length && !environment.envrc_present) {
      item.hide();
      return;
    }
    item.name = 'Kiana 项目环境';
    item.tooltip = [
      ...environment.summary,
      ...warnings.filter((line) => !environment.summary.some((entry) => entry.includes(line))),
      environment.envrc_present ? '.envrc 只读预览，不会自动执行' : '',
    ]
      .filter(Boolean)
      .join('\n');
    const text =
      warnings.length || environment.selection_required
        ? '$(warning) ' + (warnings[0] ?? '需要选择运行时环境')
        : '$(terminal) ' + (runtimes.length ? runtimes.join(' · ') : '.envrc 未执行');
    item.text = text.length > 80 ? text.slice(0, 79) + '…' : text;
    item.show();
  }

  private async askEnvironmentChoice(environment: ProjectEnvironment, cwd: string) {
    const counts = new Map<string, number>();
    for (const choice of environment.choices) {
      counts.set(choice.runtime, (counts.get(choice.runtime) ?? 0) + 1);
    }
    for (const [runtime, count] of counts) {
      if (count < 2) continue;
      const key = cwd + '|' + runtime;
      if (this.environmentAsked.has(key)) continue;
      this.environmentAsked.add(key);
      const choices = environment.choices.filter((choice) => choice.runtime === runtime);
      const picked = await vscode.window.showQuickPick(
        choices.map((choice) => ({
          label: choice.label,
          description: [choice.source, choice.version].filter(Boolean).join(' · '),
          detail: choice.bin,
          id: choice.id,
        })),
        { placeHolder: '选择 ' + runtime + ' 环境（会记住这个项目里的选择）' },
      );
      if (!picked) return;
      await this.chooseEnvironment(runtime, picked.id, cwd);
      return;
    }
  }

  private async chooseEnvironment(runtime: string, choice: string | null, cwd: string) {
    const host = this.host;
    if (!host?.ready) return;
    try {
      const environment = await host.selectEnvironment(runtime, choice, cwd);
      if (this.disposed || this.host !== host) return;
      this.environment = environment;
      this.updateEnvironmentStatus();
      if (environment.selection_required) void this.askEnvironmentChoice(environment, cwd);
    } catch (error) {
      this.error = reason(error);
      this.render();
    }
  }

  async environmentMenu() {
    const host = this.host;
    if (!host?.ready) return;
    const cwd = this.environmentCwd();
    let environment: ProjectEnvironment;
    try {
      environment = await host.environment(cwd);
    } catch (error) {
      this.error = reason(error);
      this.render();
      return;
    }
    if (this.disposed || this.host !== host) return;
    this.environment = environment;
    this.updateEnvironmentStatus();
    if (!environment.trusted) {
      void vscode.window.showInformationMessage('信任此工作区后才能识别项目环境。');
      return;
    }
    type Item = vscode.QuickPickItem & {
      runtime?: string;
      choice?: string;
      action?: 'envrc';
    };
    const items: Item[] = [];
    for (const choice of environment.choices) {
      items.push({
        label: choice.label,
        description: [choice.runtime, choice.source, choice.version].filter(Boolean).join(' · '),
        detail: choice.bin,
        runtime: choice.runtime,
        choice: choice.id,
      });
    }
    if (environment.envrc_present) {
      items.push({
        label: '查看 .envrc 内容',
        description: '只读预览，不会执行',
        action: 'envrc',
      });
    }
    for (const line of environment.problems) {
      items.push({ label: '$(warning) ' + line });
    }
    if (!items.length) {
      void vscode.window.showInformationMessage('这个项目没有声明运行时环境。');
      return;
    }
    const picked = await vscode.window.showQuickPick(items, {
      placeHolder: environment.summary[0] ?? '项目环境',
    });
    if (!picked) return;
    if (picked.action === 'envrc') {
      const preview = environment.envrc_preview ?? '（没有读到 .envrc 内容）';
      await vscode.window.showInformationMessage(
        '这个 .envrc 不会自动执行。请先核对内容，再自行决定是否使用 direnv。',
        { modal: true, detail: preview },
        '我已知晓',
      );
      return;
    }
    if (picked.runtime && picked.choice) {
      await this.chooseEnvironment(picked.runtime, picked.choice, cwd);
    }
  }

  private reviewPath: string | undefined;

  async hunk(...args: unknown[]) {
    const [path, id, action] = args;
    if (!isText(path) || !isText(id) || (action !== 'accept' && action !== 'revert')) return;
    await this.reviewAction(action, path, id);
  }

  async reviewAction(action: string, path = this.reviewPath, id = 'file') {
    const review = this.review;
    if (!this.host?.ready || this.busy || this.submitting || !review) return;
    const pending = [...review.changes.values()].filter((item) => !item.disposition && !item.combinedFrom);
    if (action === 'next' || action === 'previous') {
      if (!pending.length) return;
      const index = pending.findIndex((item) => item.path === path);
      const offset = action === 'next' ? 1 : -1;
      const next =
        pending[
          (index < 0 ? (offset > 0 ? 0 : pending.length - 1) : index + offset + pending.length) %
            pending.length
        ];
      this.reviewPath = next.path;
      await this.editor?.open(next.path);
    } else if (action === 'comment' && path) {
      const editor = vscode.window.activeTextEditor;
      const line =
        editor && projectPath(this.host.root, editor.document.fileName) === path
          ? editor.selection.active.line + 1
          : undefined;
      const value = await vscode.window.showInputBox({ prompt: '补充这处文件改动的审查意见' });
      if (value) review.comment(path, line, value);
    } else if (action === 'feedback') {
      const text = review.feedbackText();
      if (text && (await this.send(text))) review.clearFeedback();
    } else if (['accept', 'acceptAll', 'revert', 'revertAll'].includes(action)) {
      const choice = action.startsWith('accept') ? 'accept' : 'revert';
      const files = action.endsWith('All') ? pending : pending.filter((item) => item.path === path);
      if (choice === 'revert' && files.some((item) => item.source === 'unknown')) {
        const proceed = '拒绝并还原';
        if (
          (await vscode.window.showWarningMessage(
            '这些文件可能由其他程序修改。请核对审查列表后确认还原到本轮开始前。',
            { modal: true },
            proceed,
          )) !== proceed
        )
          return;
      }
      const stage = vscode.workspace
        .getConfiguration('kiana.review', vscode.Uri.file(this.host.root))
        .get<boolean>('stageOnAccept', false);
      const skipped: string[] = [];
      for (const file of files) {
        try {
          await review.act(file.path, id, choice, stage && file.canStage);
        } catch {
          skipped.push(file.path);
        }
      }
      this.error = skipped.length
        ? '保留了未保存、随后变化或无法安全处理的文件：' + skipped.join('、')
        : '';
      this.reviewPath = [...review.changes.values()].find((item) => !item.disposition)?.path;
    }
    this.editor?.changed();
    this.render();
  }

  async undo() {
    if (!this.host?.ready || this.busy || this.submitting || !this.review?.canUndo) return;
    this.reviewPath = await this.review.undo();
    this.editor?.changed();
    this.render();
  }

  async reviewMenu() {
    if (!this.review || this.mode !== 'agent' || this.busy || this.submitting) return;
    const choice = await vscode.window.showQuickPick(
      [
        { label: '下一处', action: 'next' },
        { label: '上一处', action: 'previous' },
        { label: '接受文件', action: 'accept' },
        { label: '拒绝文件', action: 'revert' },
        { label: '全部接受', action: 'acceptAll' },
        { label: '全部拒绝', action: 'revertAll' },
        { label: '写审查意见', action: 'comment' },
        { label: '发送审查意见', action: 'feedback' },
      ],
      { placeHolder: this.reviewPath ?? '审查文件' },
    );
    if (choice) await this.reviewAction(choice.action);
  }

  async returnToCheckpoint(entry?: string) {
    if (!this.host?.ready || this.busy || this.submitting || this.mode !== 'agent') return;
    await restoreCheckpoint(this.host, entry, () => this.refresh());
  }

  async undoCheckpoint() {
    if (!this.host?.ready || this.busy || this.submitting || this.mode !== 'agent') return;
    await undoCheckpoint(this.host, () => this.refresh());
  }

  private async providers(m: Record<string, unknown>) {
    const host = this.host;
    if (this.editing && m.op === 'list') {
      // Closing and reopening invalidates the old sequence in the webview.
      // Deliver the latest read after the write, never queue credentials.
      this.queuedList = { op: 'list', seq: m.seq, id: m.id };
      return;
    }
    if (this.editing || !host?.ready) {
      void this.view?.webview.postMessage({
        action: 'providers',
        scope: this.scope,
        seq: m.seq,
        failed: true,
        notice: new HostError(this.editing ? 'E_BUSY' : 'E_UNAVAILABLE').message,
      });
      return;
    }
    this.editing = true;
    let id = '',
      model = '',
      notice = '',
      failed = false;
    try {
      if (m.op === 'list') {
        this.catalog = await host.catalog();
        id = m.id === '' ? '' : providerId(m.id);
      } else {
        if (this.busy || this.submitting || this.work?.busy || (await host.snapshot()).active_turn)
          throw new HostError('E_BUSY');
        if (!this.selected) return;
        id = providerId(m.id);
        const previous = this.catalog?.providers.find((p) => p.id === id);
        if (m.op === 'create' || m.op === 'update') {
          if (m.op === 'create' && previous) throw new HostError('E_PROVIDER_EXISTS');
          if (m.op === 'update' && !previous) throw new HostError('E_CONFLICT');
          const patch = providerPatch(m, previous);
          this.catalog = await host.editProvider(id, patch, m.op === 'create');
          notice = '上游已保存。可以拉取列表，也可以手动添加模型。';
        } else if (previous && m.op === 'discover') {
          const info = await host.discover(id);
          this.catalog = await host.catalog();
          notice = info.offline ? '正在使用离线缓存。' : '已刷新可用模型。';
        } else if (previous && m.op === 'model' && isText(m.model)) {
          model = m.model.trim();
          const prior = this.catalog?.models.find(
            (item) => item.provider === id && item.id === model && item.modelType === 'chat',
          );
          const patch = modelPatch(m, prior);
          this.catalog = await host.editProvider(id, patch);
          notice = '已保存模型参数。';
          if (m.activate === true) {
            this.active = await host.selectModel(id, model);
            this.settings = await host.settings();
            this.previousSessionModel = undefined;
            this.scheduleSessionModelSync();
            notice = '已保存并设为默认模型。';
          }
        } else throw new HostError('E_CONFLICT');
        this.error = '';
        this.render();
      }
    } catch (err) {
      failed = true;
      notice =
        (notice ? notice + ' ' : '') +
        (err instanceof HostError ? err.message : '请检查上游 ID、地址、认证方式和模型参数。');
    } finally {
      this.editing = false;
      void this.view?.webview.postMessage({
        action: 'providers',
        scope: this.scope,
        seq: m.seq,
        notice,
        failed,
        id,
        model,
        ...(!failed && this.catalog ? publicCatalog(this.catalog, id) : {}),
      });
      const next = this.queuedList;
      this.queuedList = undefined;
      if (next && this.selected) await this.providers(next);
    }
  }

  async receive(m: Record<string, unknown>) {
    switch (m.action) {
      case 'planningMode':
      case 'planningReply':
        return this.planning(m);
      case 'providers':
        return this.providers(m);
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
        this.changeMode(m.value);
        if (this.mode === 'work') this.recordOpen = false;
        this.work?.show(this.workVisible);
        this.render();
        return;
      case 'conversationTerminal':
        if (this.mode === 'agent') this.outputTerminal.show();
        return;
      case 'returnToCheckpoint':
        if (isText(m.entry)) await this.returnToCheckpoint(m.entry);
        return;
      case 'newConversation':
        return this.newConversation();
      case 'selectConversation':
        if (isText(m.id)) await this.selectConversation(m.id);
        return;
      case 'closeConversation':
        if (isText(m.id)) await this.closeConversation(m.id);
        return;
      case 'renameConversation':
        if (isText(m.id) && isText(m.name)) await this.renameConversation(m.id, m.name);
        return;
      case 'archiveConversation':
        if (isText(m.id)) await this.archiveConversation(m.id, m.archived !== false);
        return;
      case 'deleteConversation':
        if (isText(m.id)) await this.deleteConversation(m.id);
        return;
      case 'forkConversation':
        if (isText(m.entry)) await this.forkConversation(m.entry);
        return;
      case 'compactConversation':
        return this.compactConversation();
      case 'newConversationWithSummary':
        return this.newConversationWithSummary();
      case 'conversationAction':
        return conversationAction(
          m,
          this.root,
          this.context.workspaceState,
          this.messages,
          async (text) => {
            if (this.mode === 'agent') await this.send(text);
          },
        );
      case 'send':
        if (isText(m.text) || Array.isArray(m.tags))
          await this.submit(
            isText(m.text) ? m.text : '',
            parseTags(m.tags),
            m.confirmSensitive === true,
            m.mode === 'agent' || m.mode === 'work' ? m.mode : this.mode,
            isText(m.conversationId) ? m.conversationId : this.snapshot?.session_id,
            m,
          );
        return;
      case 'steer':
        if (isText(m.text)) await this.steer(m.text, parseTags(m.tags), m.confirmSensitive === true);
        return;
      case 'queue':
        if (!isText(m.text)) return;
        if (m.mode === 'work') {
          if (
            !this.selected ||
            this.mode !== 'work' ||
            m.queueRevision !== this.queueRevision() ||
            m.conversationId !== this.snapshot?.session_id
          )
            return;
          this.composerNotice = 'Work 模式暂不支持排队，消息已放回输入框。';
          this.giveBack(m.text, 'work', parseTags(m.tags));
          return;
        }
        if (
          this.mode !== 'agent' ||
          !this.selected ||
          this.switching ||
          this.sessionUncertain ||
          !this.host?.ready ||
          !isText(m.conversationId) ||
          m.conversationId !== this.snapshot?.session_id ||
          m.queueRevision !== this.queueRevision()
        ) {
          this.returnAgentQueue(
            m.text,
            parseTags(m.tags),
            isText(m.conversationId) ? m.conversationId : this.queueKey(),
          );
          return;
        }
        this.enqueue(m.text, parseTags(m.tags));
        return;
      case 'queueEdit':
        if (this.currentQueue(m) && typeof m.id === 'number') await this.queueEdit(m.id);
        return;
      case 'queueDelete':
        if (typeof m.id === 'number') this.queueDelete(m.id);
        return;
      case 'queueMove':
        if (typeof m.id === 'number' && (m.delta === -1 || m.delta === 1)) this.queueMove(m.id, m.delta);
        return;
      case 'queueResume':
        if (
          this.currentQueue(m) &&
          m.id === this.queues.get(this.queueKey())?.[0]?.id &&
          !this.editingQueues.has(this.queueKey())
        )
          this.queueResume();
        return;
      case 'candidates':
        return this.candidates(m);
      case 'cancelCandidates':
        if (m.seq === this.candidateRequest?.seq) this.cancelCandidates();
        return;
      case 'sessionModel':
        if (isText(m.provider) && isText(m.id)) await this.switchSessionModel(m.provider, m.id);
        return;
      case 'stop':
        if (
          this.mode === 'agent' &&
          this.snapshot?.active_turn &&
          m.id === this.snapshot.active_turn.turn_id
        ) {
          await this.host?.interrupt(this.snapshot);
          this.pauseQueue('已停止，排队消息已暂停。请核对后继续。');
        }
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
      case 'switchVisionModel':
        return this.switchToVisionModel();
      case 'switchModelBack':
        return this.switchBackModel();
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
        if (
          this.mode === 'work' &&
          this.isCurrentWorkRow(m.scope, m.selection, m.workEpoch) &&
          isText(m.id) &&
          typeof m.index === 'number'
        )
          await this.workDecision(m.id, m.index);
        return;
      case 'diff':
        if (isText(m.path)) {
          this.reviewPath = m.path;
          await this.editor?.open(m.path, m.preview === true);
          this.editor?.changed();
          this.render();
        }
        return;
      case 'hunk':
        return this.hunk(m.path, m.id, m.choice);
      case 'reviewAction':
        if (isText(m.choice)) return this.reviewAction(m.choice, isText(m.path) ? m.path : undefined);
        return;
      case 'reviewTurn':
        if (this.review && typeof m.turn === 'string') {
          this.review.select(m.turn);
          this.reviewPath = [...this.review.changes.values()].find((file) => !file.disposition)?.path;
          this.editor?.changed();
          this.render();
        }
        return;
      case 'undo':
        return this.undo();
      case 'save':
        if (isText(m.key) && typeof m.version === 'number') await this.save(m.key, m.value, m.version);
        return;
      case 'record':
        return this.loadRecord();
      case 'recordOpen':
        this.recordOpen = m.open === true;
        if (!this.recordOpen) this.recordLoad++;
        return;
      case 'recordStep':
        if (isText(m.entryId)) await this.recordStep(m.entryId);
        return;
    }
  }

  private async loadRecord() {
    if (this.mode !== 'agent') return;
    if (this.recordPending && this.recordPendingSeq === this.recordLoad) return this.recordPending;
    const seq = ++this.recordLoad;
    const pending = this.loadRecordNow(seq);
    this.recordPending = pending;
    this.recordPendingSeq = seq;
    try {
      await pending;
    } finally {
      if (this.recordPending === pending) this.recordPending = undefined;
    }
  }

  private async loadRecordNow(seq: number) {
    const host = this.host;
    const id = this.snapshot?.session_id || this.store.active;
    if (!host || !id) {
      this.record = { ...emptyRecord(), error: '记录暂不可用' };
      this.render();
      return;
    }
    this.record = { ...(this.record ?? emptyRecord()), loading: true, error: '' };
    this.render();
    try {
      const [page, provenance] = await Promise.all([
        host.record(id),
        host.provenance().catch(() => undefined),
      ]);
      if (seq !== this.recordLoad || id !== (this.snapshot?.session_id || this.store.active)) return;
      const reply = lastAssistantText(
        this.partial.trim() ? [...this.messages, { role: 'assistant', text: this.partial }] : this.messages,
      );
      const view = buildRecordView(page.entries, reply, provenance, id);
      this.record = {
        ...view,
        generatedAtMs: page.generated_at_ms,
        skippedLines: page.skipped_lines,
      };
    } catch {
      if (seq !== this.recordLoad || id !== (this.snapshot?.session_id || this.store.active)) return;
      this.record = { ...(this.record ?? emptyRecord()), loading: false, error: '记录暂不可用' };
    }
    this.render();
  }

  private async recordStep(entryId: string) {
    const host = this.host;
    const id = this.snapshot?.session_id || this.store.active;
    if (!host || !id) return;
    const seq = this.recordLoad;
    try {
      const step = await host.recordStep(id, entryId);
      if (seq !== this.recordLoad || id !== (this.snapshot?.session_id || this.store.active)) return;
      void this.view?.webview.postMessage({
        action: 'recordStep',
        scope: this.scope,
        entryId,
        content: step.content,
        totalLines: step.content_total_lines,
        truncated: step.content_truncated,
        error: '',
      });
    } catch {
      if (seq !== this.recordLoad || id !== (this.snapshot?.session_id || this.store.active)) return;
      void this.view?.webview.postMessage({
        action: 'recordStep',
        scope: this.scope,
        entryId,
        content: '',
        totalLines: 0,
        truncated: false,
        error: '原文暂不可用',
      });
    }
  }

  render() {
    if (this.disposed) return;
    if (this.lastCount !== this.pendingCount) {
      this.lastCount = this.pendingCount;
      if (!this.selected) this.panel.updateProjects();
    }
    this.editor?.updateStatus(this.reviewPath, this.selected && this.mode === 'agent');
    this.updateEnvironmentStatus();
    if (!this.selected) return;
    const agent = this.mode === 'agent';
    if (!vscode.workspace.isTrusted) {
      this.work?.suspend();
      if (this.unsent?.mode === 'work') this.unsent = undefined;
    }
    const work = this.workVisible ? this.work : undefined;
    const running = this.busy || this.submitting;
    const changes = [...(this.review?.changes.values() ?? [])];
    const conversationId = this.snapshot?.session_id || this.store.active;
    const activeRecord = findConversation(this.store, conversationId);
    const convKey =
      this.store.items
        .map((c) =>
          [c.id, c.title, c.updatedAt, c.changedFiles, c.status, c.archived ? 1 : 0, c.source].join(':'),
        )
        .join('|') +
      '#' +
      this.store.tabs.join(',') +
      '#' +
      this.store.active;
    let conversations: ConversationItem[] | undefined;
    if (convKey !== this.postedConversationsKey) {
      this.postedConversationsKey = convKey;
      this.postedConversations = this.store.items.map((c) => ({
        id: c.id,
        title: c.title,
        updatedAt: c.updatedAt,
        changedFiles: c.changedFiles,
        status: c.status,
        archived: c.archived,
        source: c.source,
      }));
      conversations = this.postedConversations;
    }
    const tabs = this.store.tabs
      .map((id) => findConversation(this.store, id))
      .filter((item): item is ConversationRecord => item !== undefined)
      .map((item) => ({ id: item.id, title: item.title, status: item.status }));
    const usage = this.stats?.contextUsage;
    const contextUsage = usage
      ? {
          tokens: usage.tokens ?? 0,
          contextWindow: usage.context_window ?? usage.contextWindow ?? 0,
          percent: usage.percent ?? 0,
        }
      : undefined;
    this.panel.activity.render([
      ...(work
        ? [
            {
              icon: (work.epoch ? work.busy : work.loading) ? 'sync~spin' : 'comment-discussion',
              label: '管家',
              detail: work.deskStatus,
              command: {
                title: '打开管家对话',
                command: 'kiana.workDesk',
                arguments: [this.scope, this.panel.selectionRevision, work.epoch],
              },
            },
          ]
        : []),
      ...(running ? [{ icon: 'sync~spin', label: 'Agent', detail: this.tool || '处理中' }] : []),
      ...this.approvals.map((a) => ({ icon: 'shield', label: '等待审批', detail: a.risk })),
      ...(work?.activity ?? []).map((t) => {
        const info = workProjection(t);
        const unreadFailure = hasUnreadFailure(t);
        return {
          icon: 'tasklist',
          label: unreadFailure ? `失败 · ${t.objective}` : t.objective,
          detail: `${unreadFailure ? '查看工单 · ' : ''}${t.state} · ${info.route} · ${info.result}`,
          tooltip: `${info.routeDetail}\n${info.resultDetail}`,
          command: {
            title: '在 Work 中查看工单',
            command: 'kiana.workTicket',
            arguments: [t.taskId, this.scope, this.panel.selectionRevision, work?.epoch],
          },
        };
      }),
      ...(work?.epoch && !work.warning && !work.activity.length
        ? [
            {
              icon: 'info',
              label: '暂无 Work 任务或验收结果',
              detail: '',
            },
          ]
        : []),
      ...changes.map((file) => ({
        icon: 'diff',
        label: file.path,
        detail: file.disposition ? '已处理' : '待审查',
      })),
    ]);
    // Deliver only to the active Agent session, never to the Work composer.
    const returned = agent && this.webviewIsReady() && this.returnedQueues.get(conversationId);
    if (returned) {
      this.unsent = returned;
      this.returnedQueues.delete(conversationId);
    }
    void this.view?.webview.postMessage({
      action: 'state',
      mode: this.mode,
      ready:
        this.host?.ready === true && !this.switching && !this.sessionUncertain && (agent || !!work?.epoch),
      status: this.status,
      canConnect: !!this.host,
      trusted: vscode.workspace.isTrusted,
      folder: this.name,
      scope: this.scope,
      projects: this.panel.projects,
      conversationId,
      conversationTitle: activeRecord?.title ?? DEFAULT_TITLE,
      activeConversation: this.store.active,
      conversationTabs: tabs,
      ...(conversations ? { conversations } : {}),
      contextUsage: agent ? contextUsage : undefined,
      compacting: this.compacting,
      busy: agent ? running : work?.busy,
      planning: agent ? this.snapshot?.planning : undefined,
      dialogs: agent ? this.planningDialogs : [],
      turnId: agent ? this.snapshot?.active_turn?.turn_id : undefined,
      error: [this.error, this.failure].filter(Boolean).join(' ') || (!agent ? work?.warning : ''),
      unsent:
        this.unsent?.mode === this.mode && (agent || this.unsent.workDraft === work?.draftSlot)
          ? {
              id: this.unsent.id,
              text: this.unsent.text,
              ...(this.unsent.tags?.length ? { tags: this.unsent.tags } : {}),
            }
          : undefined,
      partial: agent ? this.partial : '',
      tool: agent ? this.tool : '',
      toolOutput: agent ? this.toolOutput : '',
      messages: agent ? this.decoratedMessages() : (work?.messages ?? []),
      record: agent ? this.record : undefined,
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
            hunks:
              c.status === 'modified'
                ? c.preview?.hunks
                    .filter((h) => !c.acceptedHunks?.has(h.hunk_id))
                    .map((h) => ({ id: h.hunk_id, line: changedLine(h) }))
                : undefined,
            status: c.status,
            kind: c.kind,
            source: c.source,
            disposition: c.disposition,
            pairedPath: c.paired_path,
            turnCount: c.turnCount,
            restorable: c.restorable && !c.dirtyAtStart && !this.review?.blocked(c.path),
          }))
        : [],
      canUndo: agent && this.review?.canUndo,
      reviewPath: this.reviewPath,
      reviewTurns: agent ? (this.review?.turns.map((turn) => turn.id) ?? []) : [],
      reviewSelected: this.review?.selectedTurn,
      reviewFeedback: this.review?.feedbackCount,
      preexisting: agent ? Object.entries(this.review?.preexisting ?? {}) : [],
      model: this.sessionModel?.model
        ? this.sessionModel.model.id
        : this.active?.configured
          ? this.active.model_id
          : '',
      visionAvailable: this.visionAvailableFlag(),
      hasVisionModels: agent ? this.hasVisionModels() : false,
      canSwitchBack: !!this.previousSessionModel,
      modelSwitching: this.modelSwitching,
      modelSwitchError: this.modelSwitchError,
      fallbackNotice: agent ? this.fallbackNotice : '',
      sessionModelId: this.sessionModel?.model?.id ?? '',
      sessionModelProvider: this.sessionModel?.model?.provider ?? '',
      imageCapable: agent ? this.imageCapable() : false,
      modelChoices: agent ? this.modelChoices : [],
      activeFile: agent ? this.activeFile : undefined,
      queueRevision: this.queueRevision(),
      queue: agent ? this.queueState() : [],
      queuePaused: agent ? (this.queuePaused.get(this.snapshot?.session_id ?? '') ?? '') : '',
      history: agent ? (this.sentHistory.get(this.snapshot?.session_id ?? '') ?? []) : [],
      composerNotice: this.composerNotice,
      thinking: this.active?.effective_thinking,
      hasLevels: (this.active?.supported_thinking_levels?.length ?? 0) > 1,
      settings: this.settings?.values.editor,
      version: this.settings?.version,
      location: work?.destination,
      workEpoch: agent ? undefined : work?.epoch,
      workDraft: agent ? undefined : work?.draftSlot,
      selection: this.panel.selectionRevision,
      tickets: agent
        ? []
        : (work?.tickets ?? []).map((t) => ({
            id: t.taskId,
            workEpoch: work?.epoch,
            selection: this.panel.selectionRevision,
            objective: t.objective,
            project: t.project,
            state: t.state,
            projection: workProjection(t),
            decisions: work?.decisions(t).map((d) => d.label),
          })),
    });
  }

  async close() {
    this.disposed = true;
    this.thumbnailInflight.clear();
    this.environmentStatus?.hide();
    if (this.timer) clearTimeout(this.timer);
    if (this.rereadTimer) clearTimeout(this.rereadTimer);
    if (this.paint) clearTimeout(this.paint);
    if (this.planningPoll) clearTimeout(this.planningPoll);
    this.cancelCandidates();
    this.work?.dispose();
    this.editor?.dispose();
    this.outputTerminal.dispose();
    this.disposables.forEach((d) => d.dispose());
    await this.host?.stop();
  }
}
