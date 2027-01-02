import { EditorSession, Plan, messageOf, readBlueprint, readCatalog } from "@pokoloom/island-editor/core";
import type { Field } from "@pokoloom/island-editor/core";
import type { EditorSource } from "./api";

export interface EditorState {
  /** 没有素材目录，或蓝图不能编辑时为 null。 */
  session: EditorSession | null;
  /** 蓝图能查看但不能编辑的原因。 */
  blocked: string | null;
}

/**
 * 用当前打开的目录和蓝图建立编辑会话。`land` 是现在用的岛，没有蓝图时在它上面从头规划；
 * 没有岛可用时换成示意小岛。
 */
export function startEditing({ catalog, blueprint }: EditorSource, land: Field | null = null): EditorState {
  if (!catalog) return { session: null, blocked: null };
  try {
    const known = readCatalog(catalog);
    if (blueprint) {
      return editPlan(Plan.fromBlueprint(readBlueprint(blueprint), known, undefined, land?.terrain ?? null), land);
    }
    return { session: land ? EditorSession.field(known, land) : EditorSession.island(known), blocked: null };
  } catch (cause) {
    return { session: null, blocked: messageOf(cause) };
  }
}

/** 编辑一份已有的规划。它就在现在用的岛上时，带上自己扫描过的现场情况。 */
export function editPlan(plan: Plan, land: Field | null): EditorState {
  const session = new EditorSession(plan);
  if (land && plan.terrain === land.terrain) {
    session.setSite(land.site);
    // 带着自己核实过的岛数据时，才能整栋落位。
    session.setLand(land);
  }
  return { session, blocked: null };
}
