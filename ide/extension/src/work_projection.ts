// Project only facts supplied by the Work CLI. Criteria are requirements,
// while a receipt's checks are observations and never an acceptance decision.
export type WorkProjectionInput = {
  project?: string;
  state: string;
  updatedAtMs?: number;
  activity?: { reports?: { state?: string; atMs?: number; read?: boolean }[] };
  outdated?: boolean;
  plan?: { routingNote?: string };
  routing?: { decision?: string; reason?: string } | null;
  acceptance?: { status?: string; detail?: string } | null;
  receipt?: {
    progress?: {
      checks?: string | null;
      checkResults?: { family?: string; status?: string }[];
    } | null;
  } | null;
};

const status: Record<string, string> = {
  passed: '通过',
  failed: '未通过',
  accepted: '已验收',
  rejected: '未通过验收',
  unverified: '尚未验证',
};
const family: Record<string, string> = {
  file_exists: '文件存在',
  file_non_empty: '文件非空',
  file_json_valid: 'JSON 格式',
  file_json_exact: 'JSON 内容',
  file_csv_columns: 'CSV 列名',
  file_written: '文件写入',
  tests_passed: '测试命令',
  undecidable: '人工核对',
};
const text = (value: unknown): string => (typeof value === 'string' ? value.trim() : '');
const name = (value: string, labels: Record<string, string>) => labels[value] ?? value;

export function workProjection(ticket: WorkProjectionInput) {
  const destination = text(ticket.project);
  const decision = text(ticket.routing?.decision);
  const reason = text(ticket.routing?.reason);
  const note = text(ticket.plan?.routingNote);
  const route = decision ? `路由：${decision}` : note ? `路由说明：${note}` : '路由：暂无记录';
  const routeDetail = [destination && `派工项目：${destination}`, route, reason && `原因：${reason}`]
    .filter(Boolean)
    .join('\n');
  const acceptance = text(ticket.acceptance?.status);
  const check = text(ticket.receipt?.progress?.checks);
  const old = ticket.outdated ? '（历史，需复核）' : '';
  const result = acceptance
    ? `验收${old}：${name(acceptance, status)}`
    : check
      ? `检查${old}：${name(check, status)}`
      : '验收：暂无结果';
  const checks = Array.isArray(ticket.receipt?.progress?.checkResults)
    ? ticket.receipt.progress.checkResults
        .map((entry, index) =>
          entry && text(entry.status)
            ? `第 ${index + 1} 项 · ${name(text(entry.family) || '检查', family)} · ${name(text(entry.status), status)}`
            : '',
        )
        .filter(Boolean)
    : [];
  const resultDetail = [result, text(ticket.acceptance?.detail), ...checks].filter(Boolean).join('\n');
  return { route, routeDetail, result, resultDetail, hasResult: !!(acceptance || check || checks.length) };
}

export function activityTickets<T extends WorkProjectionInput>(tickets: T[], active: T[]) {
  const open = new Set(active);
  const failed = tickets
    .filter((ticket) => !open.has(ticket) && hasUnreadFailure(ticket))
    .sort((a, b) => latestUnreadFailure(b) - latestUnreadFailure(a));
  const priority = new Set([...open, ...failed]);
  const finished = tickets
    .filter(
      (ticket) => !priority.has(ticket) && (workProjection(ticket).hasResult || hasFailureReport(ticket)),
    )
    .sort((a, b) => (b.updatedAtMs ?? 0) - (a.updatedAtMs ?? 0))
    .slice(0, 10);
  return [...active, ...failed, ...finished];
}

export function hasUnreadFailure(ticket: WorkProjectionInput) {
  return (
    ticket.activity?.reports?.some((report) => report.state === 'failed' && report.read === false) ?? false
  );
}

function hasFailureReport(ticket: WorkProjectionInput) {
  return ticket.activity?.reports?.some((report) => report.state === 'failed') ?? false;
}

function latestUnreadFailure(ticket: WorkProjectionInput) {
  return Math.max(
    0,
    ...(ticket.activity?.reports ?? [])
      .filter((report) => report.state === 'failed' && report.read === false)
      .map((report) => report.atMs ?? 0),
  );
}
