import { useCallback, useEffect, useRef, useState } from "react";
import { getWorkspace, hasBackend, openFile } from "./api";
import type { Failure, FileKind, Workspace } from "./api";

export type Notice =
  | { type: "cancelled" }
  | { type: "failed"; failure: Failure }
  /** 命令本身没有执行成功，与文件内容无关。 */
  | { type: "crashed"; detail: string };

export interface WorkspaceState {
  available: boolean;
  workspace: Workspace;
  /** 正在读取或等待选择的文件；`start` 表示启动时恢复内容。 */
  busy: FileKind | "start" | null;
  notices: Partial<Record<FileKind, Notice>>;
  open: (kind: FileKind) => void;
}

const EMPTY: Workspace = { catalog: null, blueprint: null };

export function useWorkspace(): WorkspaceState {
  const [available] = useState(hasBackend);
  const [workspace, setWorkspace] = useState(EMPTY);
  const [busy, setBusy] = useState<WorkspaceState["busy"]>(available ? "start" : null);
  const [notices, setNotices] = useState<WorkspaceState["notices"]>({});
  // 状态更新前的连续点击也只弹一个对话框。
  const opening = useRef(false);

  useEffect(() => {
    if (!available) return;
    let stale = false;
    getWorkspace()
      .then((current) => !stale && setWorkspace(current))
      .catch((error: unknown) => {
        if (!stale) setNotices({ catalog: { type: "crashed", detail: String(error) } });
      })
      .finally(() => !stale && setBusy(null));
    return () => {
      stale = true;
    };
  }, [available]);

  const open = useCallback(async (kind: FileKind) => {
    if (opening.current) return;
    opening.current = true;
    setBusy(kind);
    let notice: Notice | undefined;
    try {
      const outcome = await openFile(kind);
      if (outcome.status === "opened") setWorkspace(outcome.workspace);
      else if (outcome.status === "failed") notice = { type: "failed", failure: outcome.failure };
      else notice = { type: "cancelled" };
    } catch (error) {
      notice = { type: "crashed", detail: String(error) };
    }
    setNotices((all) => ({ ...all, [kind]: notice }));
    setBusy(null);
    opening.current = false;
  }, []);

  return { available, workspace, busy, notices, open };
}
