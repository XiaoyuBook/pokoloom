import {
  DEFAULT_LIMITS,
  type DefaultIsland,
  type IslandSurvey,
  type PersonalIsland,
  layIsland,
  messageOf,
  readDefaultIsland,
  readPersonalIsland,
} from "@pokoloom/island-editor/core";
import type { AddedCells, IslandOutcome } from "./api";
import type { Notice } from "./useWorkspace";

/** 默认岛能不能用。`blank` 是文件正常但一格数据都没有。 */
export type PresetState = { state: "ready" | "blank" | "missing" } | { state: "broken"; detail: string };

/** 现在用的岛：默认岛垫底，用户自己的数据盖在上面。 */
export interface IslandState {
  /** 两层都没有数据可用时为 null，沙盘改用示意小岛。 */
  land: IslandSurvey | null;
  preset: PresetState;
  /** 用户自己的数据用上了没有。 */
  mine: boolean;
  /** 本机存着用户数据，但读不出来。 */
  problem: Exclude<Notice, { type: "cancelled" }> | null;
  /** 刚并入一份扫描结果后有。 */
  added: AddedCells | null;
}

/** 叠好后还要放得下一份规划，否则打开沙盘时才失败。 */
function spread(preset: DefaultIsland | null, mine: PersonalIsland | null): IslandSurvey {
  const land = layIsland(preset, mine);
  const { x, z } = land.size;
  if (Math.max(x, z) > DEFAULT_LIMITS.side) {
    throw new Error(`岛的范围 ${x}×${z} 超过了沙盘的上限 ${DEFAULT_LIMITS.side}`);
  }
  return land;
}

/** 随软件发布的那一份。读不到或读不懂都不抛出，由界面说明。 */
export async function readPreset(
  load: () => Promise<string | null>,
): Promise<{ preset: DefaultIsland | null; state: PresetState }> {
  try {
    const text = await load();
    if (text === null) return { preset: null, state: { state: "missing" } };
    const preset = readDefaultIsland(text);
    // 单独能铺开才算能用，否则会连累用户自己的数据。
    if (!preset.blank) spread(preset, null);
    return { preset, state: { state: preset.blank ? "blank" : "ready" } };
  } catch (cause) {
    return { preset: null, state: { state: "broken", detail: messageOf(cause) } };
  }
}

/** 把两层叠起来。哪一层用不了就说明哪一层，另一层照常使用。 */
export function layLand(
  { preset, state }: Awaited<ReturnType<typeof readPreset>>,
  outcome: Exclude<IslandOutcome, { status: "cancelled" }> | Extract<Notice, { type: "crashed" }>,
): IslandState {
  const alone = preset && !preset.blank ? spread(preset, null) : null;
  const only = (problem: IslandState["problem"]): IslandState => ({
    land: alone,
    preset: state,
    mine: false,
    problem,
    added: null,
  });
  if (!("status" in outcome)) return only(outcome);
  if (outcome.status === "failed") return only({ type: "failed", failure: outcome.failure });
  if (outcome.island === null) return only(null);
  try {
    const mine: PersonalIsland = readPersonalIsland(outcome.island);
    if (mine.chunks.size === 0) return only(null);
    return { land: spread(preset, mine), preset: state, mine: true, problem: null, added: outcome.added };
  } catch (cause) {
    const failure = { fileName: "", code: "my_island_invalid", detail: messageOf(cause) };
    return only({ type: "failed", failure });
  }
}
