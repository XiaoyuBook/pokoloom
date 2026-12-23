import { EditorSession, Plan, messageOf, parseBlueprint, readCatalog, vec } from "@pokoloom/island-editor/core";
import type { EditorSource } from "./api";

export const NEW_PLAN_SIZE = vec(24, 8, 24);

export interface EditorState {
  /** 没有素材目录，或蓝图不能编辑时为 null。 */
  session: EditorSession | null;
  /** 蓝图能查看但不能编辑的原因。 */
  blocked: string | null;
}

/** 用当前打开的目录和蓝图建立编辑会话。没有蓝图时是一份空白规划。 */
export function startEditing({ catalog, blueprint }: EditorSource): EditorState {
  if (!catalog) return { session: null, blocked: null };
  try {
    const known = readCatalog(catalog);
    const session = blueprint
      ? new EditorSession(Plan.fromBlueprint(parseBlueprint(JSON.stringify(blueprint)), known))
      : EditorSession.empty(known, NEW_PLAN_SIZE);
    return { session, blocked: null };
  } catch (cause) {
    return { session: null, blocked: messageOf(cause) };
  }
}
