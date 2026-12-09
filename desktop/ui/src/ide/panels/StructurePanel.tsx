/** Document outline and breadcrumbs backed by language server symbols. */

import { For, Match, Switch } from "solid-js";
import type { LspDocumentSymbol, LspPosition } from "../../api/lspBridge.ts";
import { Icon } from "../../kit";
import type { Translator } from "../../i18n/index.ts";

interface StructurePanelProps {
  symbols: readonly LspDocumentSymbol[] | undefined;
  loading?: boolean;
  t: Translator;
  onOpenLocation: (line: number, column: number) => void;
}

/** Returns the editor location for a document symbol. */
export function symbolPosition(symbol: LspDocumentSymbol) {
  const start = (symbol.selectionRange ?? symbol.range).start;
  return { line: start.line + 1, column: start.character + 1 };
}

function comparePosition(left: LspPosition, right: LspPosition) {
  return left.line - right.line || left.character - right.character;
}

/** Finds the nested symbol path for an editor location. */
export function symbolBreadcrumbs(
  symbols: readonly LspDocumentSymbol[] | undefined,
  line: number,
  column: number,
): readonly LspDocumentSymbol[] {
  const position = { line: line - 1, character: column - 1 };
  const breadcrumbs: LspDocumentSymbol[] = [];
  let level = symbols;
  while (level?.length) {
    const symbol = level.find(({ range: { start, end } }) => {
      const afterStart = comparePosition(position, start);
      const beforeEnd = comparePosition(position, end);
      return afterStart >= 0 && (beforeEnd < 0 || afterStart === 0 && beforeEnd === 0);
    });
    if (!symbol) break;
    breadcrumbs.push(symbol);
    level = symbol.children;
  }
  return breadcrumbs;
}

function SymbolList(props: Pick<StructurePanelProps, "symbols" | "onOpenLocation">) {
  return <ul class="wb-file-tree">
    <For each={props.symbols}>{symbol => <li>
      <button type="button" class="wb-file" title={symbol.detail ?? symbol.name} onClick={() => {
        const { line, column } = symbolPosition(symbol);
        props.onOpenLocation(line, column);
      }}>
        <Icon name="code" size={14} /><span>{symbol.name}</span>
      </button>
      {symbol.children?.length ? <SymbolList symbols={symbol.children} onOpenLocation={props.onOpenLocation} /> : null}
    </li>}</For>
  </ul>;
}

/** Renders the selected document's language server outline. */
export function StructurePanel(props: StructurePanelProps) {
  return <section aria-label={props.t("ide.structure")} aria-busy={props.loading}>
    <Switch fallback={<SymbolList symbols={props.symbols} onOpenLocation={props.onOpenLocation} />}>
      <Match when={props.loading}><p class="wb-empty" role="status">{props.t("lab.variant.loadingState")}</p></Match>
      <Match when={!props.symbols}><p class="wb-empty" role="status">{props.t("auxiliary.unavailable")}</p></Match>
      <Match when={props.symbols?.length === 0}><p class="wb-empty">{props.t("ide.panelEmpty")}</p></Match>
    </Switch>
  </section>;
}
