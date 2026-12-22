import * as vscode from 'vscode';
import type { Host } from './host';
import { projectPath } from './review';

type Point = { entryId: string; text: string; checkpoint: string | null };
type Checkpoints = {
  sessionId: string;
  leafId: string | null;
  points: Point[];
  canUndo: boolean;
  undoId: string | null;
  undoFiles: string[];
};
type Preview = { affected: string[]; userEdits: string[]; untracked: string[]; unsupported: string[] };
type Report = {
  cancelled: boolean;
  restored?: string[];
  userEdits?: string[];
  untracked?: string[];
  unsupported?: string[];
};

const list = (host: Host) => host.rpc<Checkpoints>('list_checkpoints');
const key = ({ sessionId, leafId }: Checkpoints) => ({ sessionId, expectedLeafId: leafId });

export async function restoreCheckpoint(
  host: Host,
  entry: string | undefined,
  refresh: () => Promise<void>,
) {
  const branch = await list(host);
  const point = entry
    ? branch.points.find((item) => item.entryId === entry)
    : (
        await vscode.window.showQuickPick(
          branch.points.map((item) => ({
            label: item.text || '对话消息',
            description: item.checkpoint ? '有代码检查点' : '可回退对话',
            item,
          })),
          { placeHolder: '选择要回到的 Agent 对话消息' },
        )
      )?.item;
  if (!point) return;
  const params = { ...key(branch), entryId: point.entryId, checkpoint: point.checkpoint };
  const preview = point.checkpoint ? await host.rpc<Preview>('preview_checkpoint', params) : undefined;
  const previewText = preview
    ? [
        '将还原 ' + preview.affected.length + ' 个文件',
        ...preview.affected,
        ...[...preview.userEdits, ...preview.untracked, ...preview.unsupported].map(
          (path) => '保留 · ' + path,
        ),
      ].join('\n')
    : '此轮仅有对话检查点。';
  const choices: Record<string, string> = { 只回退对话: 'conversation' };
  if (preview) {
    choices['只回退代码'] = 'code';
    choices['回退代码与对话'] = 'both';
  }
  const selected = await vscode.window.showWarningMessage(
    '回到这条消息之前',
    {
      modal: true,
      detail: previewText,
    },
    ...Object.keys(choices),
  );
  const mode = selected && choices[selected];
  if (!mode) return;
  if (
    mode !== 'conversation' &&
    vscode.workspace.textDocuments.some(
      (doc) =>
        doc.isDirty &&
        doc.uri.scheme === 'file' &&
        preview?.affected.includes(projectPath(host.root, doc.fileName) ?? ''),
    )
  ) {
    await vscode.window.showWarningMessage('检查点涉及未保存的文件。请先处理编辑，再重新预览回退。');
    return;
  }
  const result = await host.rpc<Report>('restore_checkpoint', { ...params, mode });
  if (result.cancelled) return;
  await refresh();
  const skipped = [...(result.userEdits ?? []), ...(result.untracked ?? []), ...(result.unsupported ?? [])];
  if (skipped.length)
    void vscode.window.showInformationMessage('保留了此检查点无法安全还原的文件 · ' + skipped.join('、'));
}

export async function undoCheckpoint(host: Host, refresh: () => Promise<void>) {
  const branch = await list(host);
  if (!branch.canUndo) return;
  const proceed = '恢复回退前的状态';
  if (
    (await vscode.window.showWarningMessage(
      '撤销上次按轮回退',
      {
        modal: true,
        detail: branch.undoFiles.join('\n'),
      },
      proceed,
    )) !== proceed
  )
    return;
  if (
    vscode.workspace.textDocuments.some(
      (doc) =>
        doc.isDirty &&
        doc.uri.scheme === 'file' &&
        branch.undoFiles.includes(projectPath(host.root, doc.fileName) ?? ''),
    )
  ) {
    await vscode.window.showWarningMessage('要恢复的文件中有未保存的编辑。请处理后再试。');
    return;
  }
  await host.rpc('undo_checkpoint', { ...key(branch), undoId: branch.undoId });
  await refresh();
}
