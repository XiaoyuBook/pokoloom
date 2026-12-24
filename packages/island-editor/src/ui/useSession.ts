import { useSyncExternalStore } from "react";
import type { EditorSession, SessionState } from "../core";

/** 只在选取的值变化时重新渲染。`pick` 须返回状态里已有的引用或基本类型。 */
export function useSession<T>(session: EditorSession, pick: (s: SessionState) => T): T {
  return useSyncExternalStore(session.subscribe, () => pick(session.state));
}
