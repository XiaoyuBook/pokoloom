import { EditorSession } from "@pokoloom/island-editor/core";
import type { Plan } from "@pokoloom/island-editor/core";
import type { AssetPackSource } from "@pokoloom/island-editor";
import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  beginCloseSession,
  closeBlueprint,
  getSnapshot,
  hasBackend,
  openAssetPack,
  openFile,
  readAssetPackFile,
  saveBlueprint,
  markUnsavedSyncUnknown,
  confirmCloseState,
  setUnsaved,
} from "./api";
import type { Failure, FileKind, Snapshot, Workspace } from "./api";
import { issueMessage } from "./messages";
import { startEditing } from "./plan";
import type { EditorState } from "./plan";

export type Notice =
  | { type: "cancelled" }
  | { type: "failed"; failure: Failure }
  /** 命令本身没有执行成功，与文件内容无关。 */
  | { type: "crashed"; detail: string };

export type UnsavedChoice = "save" | "discard" | "cancel";

/** 正在询问用户怎么处理未保存的改动。 */
export interface UnsavedQuestion {
  /** 刚才选了保存但没有成功的原因。 */
  problem: Notice | undefined;
  answer: (choice: UnsavedChoice) => void;
}

export interface WorkspaceState extends EditorState {
  available: boolean;
  workspace: Workspace;
  /** 正在做的文件操作，期间编辑器和其他文件操作停用。`start` 表示启动时恢复内容。 */
  busy: FileKind | "start" | "save" | "new" | "pack" | null;
  notices: Partial<Record<FileKind, Notice>>;
  /** 沙盘里有没写入文件的改动。 */
  unsaved: boolean;
  syncUncertain: boolean;
  question: UnsavedQuestion | null;
  assetPack: AssetPackSource | null;
  /** 没有成功时返回原因；用户在提示里选择返回时算取消。 */
  open: (kind: FileKind) => Promise<Notice | undefined>;
  save: (input?: string | { text: string; revision: number }) => Promise<Notice | undefined>;
  /** 放下当前蓝图，改为编辑这份新规划。不传时用当前目录新建空白规划。 */
  newPlan: (plan?: Plan) => Promise<Notice | undefined>;
  chooseAssetPack: () => Promise<Notice | undefined>;
}

const EMPTY: Workspace = { catalog: null, blueprint: null };
const CANCELLED: Notice = { type: "cancelled" };
const crashed = (error: unknown): Notice => ({ type: "crashed", detail: String(error) });
const never = () => () => {};

/**
 * 当前打开的素材目录、蓝图和编辑会话。所有页面共用这一份：
 * 已保存的内容以 Rust 端为准，会话里只多出还没保存的改动。
 */
export function useWorkspace(): WorkspaceState {
  const [available] = useState(hasBackend);
  const [workspace, setWorkspace] = useState(EMPTY);
  const [editor, setEditor] = useState<EditorState>({ session: null, blocked: null });
  const [busy, setBusy] = useState<WorkspaceState["busy"]>(available ? "start" : null);
  const [notices, setNotices] = useState<WorkspaceState["notices"]>({});
  const [question, setQuestion] = useState<UnsavedQuestion | null>(null);
  const [assetPack, setAssetPack] = useState<AssetPackSource | null>(null);
  const [syncUncertain, setSyncUncertain] = useState(false);
  const [syncEpoch, setSyncEpoch] = useState<number | null>(null);

  const { session } = editor;
  const unsaved = useSyncExternalStore(session?.subscribe ?? never, () => session?.state.dirty ?? false);
  // 异步操作完成时要用最新的会话，而不是发起时那次渲染的。
  const current = useRef(session);
  current.current = session;
  const syncEpochRef = useRef<number | null>(null);
  const syncSeq = useRef(0);
  const syncAttempt = useRef(0);

  const actions = useMemo(() => {
    // 状态更新前的连续点击也只执行一次。
    let running = false;
    const exclusive = async (work: () => Promise<Notice | undefined>): Promise<Notice | undefined> => {
      if (running) return CANCELLED;
      running = true;
      try {
        return await work();
      } catch (error) {
        return crashed(error);
      } finally {
        running = false;
        setBusy(null);
      }
    };
    const show = ({ workspace, editor }: Snapshot, state?: EditorState) => {
      setWorkspace(workspace);
      setEditor(state ?? startEditing(editor));
    };

    const write = async (input?: string | { text: string; revision: number }): Promise<Notice | undefined> => {
      const session = current.current;
      if (!session) return CANCELLED;
      setBusy("save");
      const revision = typeof input === "object" ? input.revision : session.state.revision;
      const text = typeof input === "string" ? input : input?.text ?? session.exportBlueprint();
      const outcome = await saveBlueprint(text);
      if (outcome.status === "failed") return { type: "failed", failure: outcome.failure };
      if (outcome.status === "cancelled") return CANCELLED;
      setWorkspace(outcome.workspace);
      // 等待期间又改过的内容不在这份文件里。
      if (session.state.revision === revision) session.markExported();
      return undefined;
    };

    /** 返回 false 时必须放弃接下来的操作。保存失败或取消后继续询问。 */
    const mayDiscard = async (): Promise<boolean> => {
      let problem: Notice | undefined;
      while (current.current?.state.dirty) {
        const choice = await new Promise<UnsavedChoice>((answer) => setQuestion({ problem, answer }));
        setQuestion(null);
        if (choice === "cancel") return false;
        if (choice === "discard") return true;
        const failure = await write().catch(crashed);
        setBusy(null);
        problem = failure?.type === "cancelled" ? undefined : failure;
      }
      return true;
    };

    const open = async (kind: FileKind) => {
      // 被正在进行的操作挡住时什么都没发生，不能说成没有选择文件。
      if (running) return CANCELLED;
      const notice = await exclusive(async () => {
        if (!(await mayDiscard())) return CANCELLED;
        setBusy(kind);
        const outcome = await openFile(kind);
        if (outcome.status === "failed") return { type: "failed", failure: outcome.failure };
        if (outcome.status === "cancelled") return CANCELLED;
        show(outcome.snapshot);
        return undefined;
      });
      setNotices((all) => ({ ...all, [kind]: notice }));
      return notice;
    };

    return {
      show,
      open,
      save: (input?: string | { text: string; revision: number }) => exclusive(() => write(input)),
      newPlan: (plan?: Plan) =>
        exclusive(async () => {
          if (!(await mayDiscard())) return CANCELLED;
          setBusy("new");
          const snapshot = await closeBlueprint();
          show(snapshot, plan && { session: new EditorSession(plan), blocked: null });
          return undefined;
        }),
      chooseAssetPack: () =>
        exclusive(async () => {
          setBusy("pack");
          try {
            const id = await openAssetPack();
            if (id === null) return CANCELLED;
            setAssetPack(packSource(id));
            return undefined;
          } catch (code) {
            // 后端以错误码拒绝，其余是命令本身没有执行成功。
            if (typeof code !== "string") throw code;
            return { type: "failed", failure: { fileName: "", code, detail: "" } };
          }
        }),
    };
  }, []);

  useEffect(() => {
    if (!available) return;
    let stale = false;
    getSnapshot()
      .then((snapshot) => !stale && actions.show(snapshot))
      .catch((error: unknown) => {
        if (!stale) setNotices({ catalog: crashed(error) });
      })
      .finally(() => !stale && setBusy(null));
    return () => {
      stale = true;
    };
  }, [available, actions]);

  useEffect(() => {
    if (!available) return;
    let stale = false;
    beginCloseSession()
      .then((epoch) => {
        if (stale) return;
        syncEpochRef.current = epoch;
        syncSeq.current = 0;
        setSyncEpoch(epoch);
      })
      .catch((error: unknown) => {
        if (stale) return;
        setSyncUncertain(true);
        console.error("初始化关闭保护会话失败", error);
      });
    return () => {
      stale = true;
    };
  }, [available]);

  useEffect(() => {
    if (!available || syncEpoch === null) return;
    const revision = ++syncSeq.current;
    const attemptId = ++syncAttempt.current;
    void (async () => {
      for (let attempt = 0; attempt < 3; attempt += 1) {
        if (attemptId !== syncAttempt.current) return;
        try {
          await setUnsaved(syncEpoch, revision, unsaved);
          if (attemptId === syncAttempt.current) setSyncUncertain(false);
          return;
        } catch (error) {
          if (attempt === 2) {
            if (attemptId !== syncAttempt.current) return;
            setSyncUncertain(true);
            await markUnsavedSyncUnknown(syncEpoch).catch(() => undefined);
            console.error("同步未保存状态失败", error);
          } else await new Promise((resolve) => setTimeout(resolve, 25 * 2 ** attempt));
        }
      }
    })();
  }, [available, syncEpoch, unsaved]);

  useEffect(() => {
    if (!available || (!unsaved && !syncUncertain)) return;
    // 关闭窗口由 Rust 端提示，这里拦住刷新。
    const keep = (event: BeforeUnloadEvent) => event.preventDefault();
    addEventListener("beforeunload", keep);
    return () => removeEventListener("beforeunload", keep);
  }, [available, unsaved, syncUncertain]);

  useEffect(() => {
    if (!available) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen<{ token: number }>("pokoloom://close-check", (event) => {
      const epoch = syncEpochRef.current;
      if (epoch === null) return;
      const revision = ++syncSeq.current;
      const dirty = current.current?.state.dirty ?? false;
      void confirmCloseState(event.payload.token, epoch, revision, dirty).catch(() => {
        void markUnsavedSyncUnknown(epoch);
      });
    }).then((cleanup) => {
      if (disposed) cleanup();
      else unlisten = cleanup;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [available]);

  const { open, save, newPlan, chooseAssetPack } = actions;
  return {
    ...editor,
    available,
    workspace,
    busy,
    notices,
    unsaved,
    syncUncertain,
    question,
    assetPack,
    open,
    save,
    newPlan,
    chooseAssetPack,
  };
}

function packSource(pack: number): AssetPackSource {
  return {
    async read(path) {
      try {
        return new Blob([await readAssetPackFile(pack, path)]);
      } catch (code) {
        if (code === "file_not_found") return null;
        throw new Error(`${issueMessage(String(code)).title}：${path}`);
      }
    },
  };
}
