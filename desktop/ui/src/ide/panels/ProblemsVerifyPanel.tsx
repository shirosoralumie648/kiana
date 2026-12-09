/** Combines editor language findings with Work verification controls. */

import { createSignal, For, Match, Show, Switch } from "solid-js";
import type { JSX } from "solid-js";
import type { LspDiagnostic } from "../../api/lspBridge.ts";
import { Button, Icon } from "../../kit";
import type { Translator } from "../../i18n/index.ts";
import type { FileRangeAnchor } from "../editor/editorAnchors.ts";

/** LSP diagnostic annotated with its workspace path. */
export interface EditorDiagnostic extends LspDiagnostic {
  readonly path: string;
}

interface ProblemsVerifyPanelProps {
  diagnostics: readonly EditorDiagnostic[] | undefined;
  verification?: JSX.Element;
  onOpenLocation: (path: string, line: number, column: number) => void;
  onSteer?: (text: string, anchor: FileRangeAnchor) => Promise<unknown>;
  t: Translator;
}

/** Converts a language finding into a file range for steering. */
export function diagnosticFileRange(diagnostic: EditorDiagnostic): FileRangeAnchor {
  const { start, end } = diagnostic.range;
  const startLine = start.line + 1;
  const endLine = end.line + (end.character === 0 ? 0 : 1);
  return { kind: "file_range", path: diagnostic.path, start_line: startLine, end_line: Math.max(startLine, endLine) };
}

function DiagnosticRow(props: Omit<ProblemsVerifyPanelProps, "diagnostics" | "verification"> & { diagnostic: EditorDiagnostic }) {
  const [submission, setSubmission] = createSignal<"sending" | "sent" | "failed">();
  const diagnostic = () => props.diagnostic;
  const start = () => diagnostic().range.start;
  const label = () => `${diagnostic().path}:${start().line + 1}:${start().character + 1}`;
  const tone = () => diagnostic().severity === 1 ? "var(--kiana-error)"
    : diagnostic().severity === 2 ? "var(--kiana-warning)" : "var(--kiana-info)";

  async function fix() {
    if (!props.onSteer || submission() === "sending" || submission() === "sent") return;
    const item = diagnostic();
    const anchor = diagnosticFileRange(item);
    const location = anchor.start_line === anchor.end_line ? `line ${anchor.start_line}` : `lines ${anchor.start_line}–${anchor.end_line}`;
    setSubmission("sending");
    try {
      await props.onSteer(`Fix the diagnostic in ${JSON.stringify(item.path)} at ${location}.\n\n${JSON.stringify(item.message)}`, anchor);
      setSubmission("sent");
    } catch {
      setSubmission("failed");
    }
  }

  return <li class="editor-problem">
    <button type="button" class="wb-file editor-problem-location" onClick={() => {
      props.onOpenLocation(diagnostic().path, start().line + 1, start().character + 1);
    }}>
      <Icon name="problems" size={14} style={{ color: tone() }} />
      <span>{diagnostic().message} <small>{label()}</small></span>
    </button>
    <Show when={props.onSteer}>
      <Button size="sm" variant="ghost" disabled={submission() === "sending" || submission() === "sent"} onClick={() => void fix()}>
        {props.t(submission() === "sending" ? "auxiliary.sending_feedback" : "ide.live.file.fix_diagnostic")}
      </Button>
    </Show>
    <Show when={submission() === "sent"}><small role="status">{props.t("auxiliary.sent_feedback")}</small></Show>
    <Show when={submission() === "failed"}><small role="alert">{props.t("auxiliary.send_failed")}</small></Show>
  </li>;
}

/** Renders diagnostics and verification state with navigation and steering actions. */
export function ProblemsVerifyPanel(props: ProblemsVerifyPanelProps) {
  return <section aria-label={props.t("ide.problems")}>
    <Switch fallback={<ul class="wb-file-tree" aria-label={props.t("cloud_status.tier.diagnostics")}>
      <For each={props.diagnostics}>{diagnostic => <DiagnosticRow diagnostic={diagnostic} t={props.t}
        onOpenLocation={props.onOpenLocation} onSteer={props.onSteer} />}</For>
    </ul>}>
      <Match when={!props.diagnostics}><p class="wb-empty" role="status">{props.t("auxiliary.unavailable")}</p></Match>
      <Match when={props.diagnostics?.length === 0}><p class="wb-empty">{props.t("ide.panelEmpty")}</p></Match>
    </Switch>
    {props.verification}
  </section>;
}
