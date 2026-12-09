/** Localized labels for desktop workspace search controls. */

import { createTranslator, resolveLocale } from "../../i18n/index.ts";

/** Returns the search strings for the requested locale. */
export function searchLabels(locale?: string) {
  const { t } = createTranslator(resolveLocale(locale));
  const counted = (key: "results" | "previewCount" | "replaced", count: number) =>
    t(`ide.search.workspace.${key}.${count === 1 ? "one" : "other"}`, { count });
  return {
    searching: t("ide.search.workspace.searching"),
    filesUnavailable: t("ide.search.workspace.filesUnavailable"),
    symbolsUnavailable: t("ide.search.workspace.symbolsUnavailable"),
    symbolsNeedFile: t("ide.search.workspace.symbolsNeedFile"),
    find: t("ide.search.workspace.find"),
    replace: t("ide.search.workspace.replace"),
    query: t("ide.search.workspace.query"),
    replacement: t("ide.search.workspace.replacement"),
    caseSensitive: t("ide.search.workspace.caseSensitive"),
    regex: t("ide.search.workspace.regex"),
    glob: t("ide.search.workspace.glob"),
    literalReplace: t("ide.search.workspace.literalReplace"),
    offline: t("ide.search.workspace.offline"),
    noMatches: t("ide.search.workspace.noMatches"),
    changeSearch: t("ide.search.workspace.changeSearch"),
    replaceLimit: t("ide.search.workspace.replaceLimit"),
    preview: t("ide.search.workspace.preview"),
    previewing: t("ide.search.workspace.previewing"),
    confirm: t("ide.search.workspace.confirm"),
    applying: t("ide.search.workspace.applying"),
    noChanges: t("ide.search.workspace.noChanges"),
    conflict: t("ide.search.workspace.conflict"),
    undoConflict: t("ide.search.workspace.undoConflict"),
    undoExpired: t("ide.search.workspace.undoExpired"),
    undo: t("ide.search.workspace.undo"),
    dismiss: t("ide.search.workspace.dismiss"),
    restored: t("ide.search.workspace.restored"),
    openLine: t("ide.search.workspace.openLine"),
    showContext: t("ide.search.workspace.showContext"),
    contextUnavailable: t("ide.search.workspace.contextUnavailable"),
    failed: t("ide.search.workspace.failed"),
    globExample: t("ide.search.glob_example"),
    results: (count: number) => counted("results", count),
    previewCount: (count: number) => counted("previewCount", count),
    replaced: (count: number) => counted("replaced", count),
  };
}
