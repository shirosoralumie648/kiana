/**
 * 多对话的数据模型和纯逻辑，不依赖 VS Code API，便于单测。
 *
 * 持久化格式带 version，旧版本或损坏内容按空存储处理，不覆盖用户现有内容。
 */

export type ConversationStatus = 'idle' | 'running' | 'waiting' | 'archived';

export type ConversationRecord = {
  id: string;
  title: string;
  customTitle: boolean;
  createdAt: number;
  updatedAt: number;
  changedFiles: number;
  status: ConversationStatus;
  archived: boolean;
  source: 'ide' | 'terminal';
  sessionPath: string | undefined;
  parentId: string | undefined;
  contextTokens: number | undefined;
};

export type ConversationStore = {
  version: 1;
  items: ConversationRecord[];
  tabs: string[];
  active: string;
};

export type HostSessionHeader = {
  session_id: string;
  name?: string | null;
  created_at_ms?: number;
  updated_at_ms?: number;
};

export const DEFAULT_TITLE = '新对话';
const MAX_TITLE = 40;
const MAX_TABS = 8;

export function emptyStore(): ConversationStore {
  return { version: 1, items: [], tabs: [], active: '' };
}

export function autoTitle(text: string, max = MAX_TITLE): string {
  const line = text.replace(/\s+/g, ' ').trim();
  if (!line) return DEFAULT_TITLE;
  if (line.length <= max) return line;
  return line.slice(0, max - 1).trimEnd() + '…';
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function textOf(value: unknown): string {
  return typeof value === 'string' ? value : '';
}

function numberOf(value: unknown): number {
  return typeof value === 'number' && Number.isFinite(value) ? value : 0;
}

function parseRecord(value: unknown): ConversationRecord | undefined {
  if (!isRecord(value)) return undefined;
  const id = textOf(value.id).trim();
  if (!id) return undefined;
  const archived = value.archived === true;
  const rawStatus = textOf(value.status);
  const status: ConversationStatus =
    rawStatus === 'running' || rawStatus === 'waiting' || rawStatus === 'archived' || rawStatus === 'idle'
      ? rawStatus
      : archived
        ? 'archived'
        : 'idle';
  const source = value.source === 'terminal' ? 'terminal' : 'ide';
  const createdAt = numberOf(value.createdAt);
  const updatedAt = numberOf(value.updatedAt) || createdAt;
  const sessionPath = textOf(value.sessionPath);
  const parentId = textOf(value.parentId);
  return {
    id,
    title: textOf(value.title).trim() || DEFAULT_TITLE,
    customTitle: value.customTitle === true,
    createdAt,
    updatedAt,
    changedFiles: Math.max(0, Math.floor(numberOf(value.changedFiles))),
    status: archived ? 'archived' : status,
    archived,
    source,
    sessionPath: sessionPath || undefined,
    parentId: parentId || undefined,
    contextTokens:
      value.contextTokens === undefined ? undefined : Math.max(0, numberOf(value.contextTokens)),
  };
}

/** 从 workspaceState 里读出来的任意值恢复存储，不认识的内容直接忽略。 */
export function parseStore(value: unknown): ConversationStore {
  if (!isRecord(value)) return emptyStore();
  const items: ConversationRecord[] = [];
  const seen = new Set<string>();
  if (Array.isArray(value.items)) {
    for (const raw of value.items) {
      const item = parseRecord(raw);
      if (!item || seen.has(item.id)) continue;
      seen.add(item.id);
      items.push(item);
    }
  }
  const tabs: string[] = [];
  if (Array.isArray(value.tabs)) {
    for (const raw of value.tabs) {
      const id = textOf(raw);
      if (!id || !seen.has(id) || tabs.includes(id)) continue;
      tabs.push(id);
    }
  }
  const activeRaw = textOf(value.active);
  const active = activeRaw && seen.has(activeRaw) ? activeRaw : (tabs[0] ?? '');
  return { version: 1, items, tabs, active };
}

export function serializeStore(store: ConversationStore): ConversationStore {
  return {
    version: 1,
    items: store.items.map((item) => ({ ...item })),
    tabs: [...store.tabs],
    active: store.active,
  };
}

export function findConversation(store: ConversationStore, id: string): ConversationRecord | undefined {
  return store.items.find((item) => item.id === id);
}

/** 新建一条对话记录；不自动加入标签，由调用方决定。 */
export function createConversation(
  id: string,
  now: number,
  extra?: {
    title?: string;
    source?: 'ide' | 'terminal';
    parentId?: string;
    sessionPath?: string;
    archived?: boolean;
  },
): ConversationRecord {
  const archived = extra?.archived === true;
  return {
    id,
    title: extra?.title?.trim() || DEFAULT_TITLE,
    customTitle: false,
    createdAt: now,
    updatedAt: now,
    changedFiles: 0,
    status: archived ? 'archived' : 'idle',
    archived,
    source: extra?.source ?? 'ide',
    sessionPath: extra?.sessionPath,
    parentId: extra?.parentId,
    contextTokens: undefined,
  };
}

export function ensureConversation(
  store: ConversationStore,
  id: string,
  now: number,
  extra?: { title?: string; source?: 'ide' | 'terminal'; parentId?: string; sessionPath?: string },
): ConversationRecord {
  const existing = findConversation(store, id);
  if (existing) return existing;
  const record = createConversation(id, now, extra);
  store.items.push(record);
  return record;
}

/** 打开标签；超过上限时挤掉最久没更新的非活动标签。 */
export function addTab(store: ConversationStore, id: string): void {
  if (!findConversation(store, id)) return;
  store.active = id;
  if (store.tabs.includes(id)) return;
  store.tabs.push(id);
  while (store.tabs.length > MAX_TABS) {
    const index = store.tabs.findIndex((tab) => tab !== store.active);
    if (index < 0) break;
    store.tabs.splice(index, 1);
  }
}

/** 关闭标签；关掉当前标签时优先切到相邻标签。 */
export function closeTab(store: ConversationStore, id: string): void {
  const index = store.tabs.indexOf(id);
  if (index < 0) return;
  store.tabs.splice(index, 1);
  if (store.active !== id) return;
  if (store.tabs.length === 0) {
    store.active = id;
    return;
  }
  store.active = store.tabs[Math.min(index, store.tabs.length - 1)] ?? store.tabs[0] ?? '';
}

export function removeConversation(store: ConversationStore, id: string): void {
  const index = store.items.findIndex((item) => item.id === id);
  if (index >= 0) store.items.splice(index, 1);
  const tab = store.tabs.indexOf(id);
  if (tab >= 0) store.tabs.splice(tab, 1);
  if (store.active === id) {
    store.active = store.tabs[0] ?? store.items.find((item) => !item.archived)?.id ?? '';
  }
}

export function renameConversation(
  store: ConversationStore,
  id: string,
  name: string,
  now: number,
): boolean {
  const record = findConversation(store, id);
  const title = name.replace(/\s+/g, ' ').trim();
  if (!record || !title) return false;
  record.title = title.slice(0, 120);
  record.customTitle = true;
  record.updatedAt = now;
  return true;
}

export function setArchived(store: ConversationStore, id: string, archived: boolean, now: number): boolean {
  const record = findConversation(store, id);
  if (!record) return false;
  record.archived = archived;
  record.status = archived ? 'archived' : 'idle';
  record.updatedAt = now;
  if (archived) {
    const tab = store.tabs.indexOf(id);
    if (tab >= 0) store.tabs.splice(tab, 1);
    if (store.active === id)
      store.active = store.tabs[0] ?? store.items.find((item) => !item.archived)?.id ?? id;
  }
  return true;
}

/** 把 Host 返回的会话列表合进本地记录；已有记录的自定义标题不被覆盖。 */
export function mergeHostSessions(
  store: ConversationStore,
  headers: HostSessionHeader[],
  now: number,
): ConversationRecord[] {
  const added: ConversationRecord[] = [];
  for (const header of headers) {
    const id = textOf(header.session_id).trim();
    if (!id) continue;
    const createdAt = numberOf(header.created_at_ms) || now;
    const updatedAt = numberOf(header.updated_at_ms) || createdAt;
    const name = textOf(header.name).trim();
    const existing = findConversation(store, id);
    if (existing) {
      if (name && !existing.customTitle) {
        existing.title = name;
        existing.customTitle = true;
        existing.updatedAt = Math.max(existing.updatedAt, updatedAt);
      } else if (updatedAt > existing.updatedAt) {
        existing.updatedAt = updatedAt;
      }
      continue;
    }
    const record = createConversation(id, createdAt, {
      title: name || DEFAULT_TITLE,
      source: 'terminal',
    });
    record.customTitle = name !== '';
    record.updatedAt = updatedAt;
    store.items.push(record);
    added.push(record);
  }
  return added;
}

/** 历史列表过滤：按标题或 id 不区分大小写匹配，默认隐藏已归档，按更新时间倒序。 */
export function filterConversations(
  items: ConversationRecord[],
  query: string,
  includeArchived: boolean,
): ConversationRecord[] {
  const needle = query.trim().toLowerCase();
  const result = items.filter((item) => {
    if (item.archived && !includeArchived) return false;
    if (!needle) return true;
    return item.title.toLowerCase().includes(needle) || item.id.toLowerCase().includes(needle);
  });
  return result.sort((a, b) => b.updatedAt - a.updatedAt || a.id.localeCompare(b.id));
}
