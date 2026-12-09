/** Converts editor selections and agent change ranges into workbench annotations. */

import type { AgentFileHunk, SteerAnchor } from "../../api/kianaWire.ts";

/** File-and-range steering anchor sent to the daemon. */
export type FileRangeAnchor = Extract<SteerAnchor, { kind: "file_range" }>;

type SelectionRange = {
  startLineNumber: number; startColumn: number;
  endLineNumber: number; endColumn: number;
};

/** Builds a steering anchor from a non-empty editor selection. */
export function selectionAnchor(path: string, range: SelectionRange): FileRangeAnchor | undefined {
  const { startLineNumber, startColumn, endLineNumber, endColumn } = range;
  if (!path || startLineNumber < 1 || endLineNumber < startLineNumber
    || (startLineNumber === endLineNumber && endColumn <= startColumn)) return;
  const end = endLineNumber > startLineNumber && endColumn === 1 ? endLineNumber - 1 : endLineNumber;
  return { kind: "file_range", path, start_line: startLineNumber, end_line: end };
}

/** Projects agent file hunks into line decorations for the current buffer. */
export function agentGutterDecorations(hunks: readonly AgentFileHunk[], lines: number, stale: boolean) {
  return hunks.flatMap(hunk => {
    const start = hunk?.start_line;
    const end = hunk?.end_line;
    if (!Number.isSafeInteger(start) || !Number.isSafeInteger(end) || start < 1 || end < start
      || start > lines || !["add", "modify", "delete"].includes(hunk.kind)) return [];
    const tone = stale ? "stale" : hunk.kind === "add" ? "add" : "mod";
    const range = { startLineNumber: start, startColumn: 1, endLineNumber: Math.min(end, lines), endColumn: 1 };
    return [{ hunk, range, options: {
      isWholeLine: true,
      linesDecorationsClassName: `editor-agent-gutter editor-agent-gutter-${tone}`,
      glyphMarginClassName: `editor-agent-glyph editor-agent-gutter-${tone}`,
    } }];
  });
}
