/** Presents live repository changes and agent file activity in the workbench. */

import { createMemo } from "solid-js";
import type { ChangesDiffPanelProps, ChangesWork } from "./panels/ChangesDiffPanel.tsx";
import { ChangesDiffPanel } from "./panels/ChangesDiffPanel.tsx";
import { string } from "../state/liveProjection.ts";

/** Agent change information displayed alongside a path. */
export interface LiveFileFootprint {
  workIds: ReadonlySet<string>;
  verified: boolean;
}

interface LiveChangesProps extends Omit<ChangesDiffPanelProps, "worksByPath" | "verifiedPaths"> {
  work: readonly Readonly<Record<string, unknown>>[];
  footprints?: ReadonlyMap<string, LiveFileFootprint>;
}

/** Renders the selected live Git diff and its available hunk actions. */
export function LiveChangesDiff(props: LiveChangesProps) {
  const worksByPath = createMemo(() => {
    const titles = new Map(props.work.map(work => [string(work.work_uid), string(work.title)]));
    const paths = new Map<string, readonly ChangesWork[]>();
    for (const [path, footprint] of props.footprints ?? []) {
      if (footprint.workIds.size) paths.set(path, [...footprint.workIds].map(id => ({ id, title: titles.get(id) ?? id })));
    }
    return paths;
  });
  const verifiedPaths = createMemo(() => new Set(
    [...props.footprints ?? []].flatMap(([path, footprint]) => footprint.verified ? [path] : []),
  ));

  return <ChangesDiffPanel {...props} worksByPath={worksByPath()} verifiedPaths={verifiedPaths()} />;
}
