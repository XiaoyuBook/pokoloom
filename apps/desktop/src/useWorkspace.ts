import { PackError, messageOf, readPack } from "@pokoloom/island-editor/core";
import type { AssetPackSource, Plan } from "@pokoloom/island-editor/core";
import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  addIslandScan,
  beginCloseSession,
  clearMyIsland,
  closeAssetPack,
  closeBlueprint,
  getSnapshot,
  hasBackend,
  keepAssetPack,
  openAssetPack,
  openFile,
  readAssetPackFile,
  readMyIsland,
  restoreRecent,
  saveBlueprint,
  markUnsavedSyncUnknown,
  confirmCloseState,
  setUnsaved,
} from "./api";
import type { Failure, FileKind, IslandOutcome, Snapshot, Workspace } from "./api";
import { layLand, readPreset } from "./island";
import type { IslandState } from "./island";
import { issueMessage } from "./messages";
import { editPlan, startEditing } from "./plan";
import type { EditorState } from "./plan";
import { loadPreset } from "./preset";

export type Notice =
  | { type: "cancelled" }
  | { type: "failed"; failure: Failure }
  /** 文件夹读得到，但不是能用的素材包。 */
  | { type: "unusable"; reason: string }
  /** 命令本身没有执行成功，与文件内容无关。 */
  | { type: "crashed"; detail: string };

export type UnsavedChoice = "save" | "discard" | "cancel";

/** 正在询问用户怎么处理未保存的改动。 */
export interface UnsavedQuestion {
  /** 刚才选了保存但没有成功的原因。 */
  problem: Notice | undefined;
  /** 开始询问时焦点在哪里，问完要还回去。存过一次没成、又问一遍时，仍是最初那里。 */
  from: Element | null;
  answer: (choice: UnsavedChoice) => void;
}

export interface WorkspaceState extends EditorState {
  available: boolean;
  workspace: Workspace;
  /** 正在做的文件操作，期间编辑器和其他文件操作停用。`start` 表示启动时恢复内容。 */
  busy: FileKind | "start" | "save" | "new" | "pack" | "island" | null;
  /** 每种操作最近一次没有完成的原因。换了蓝图或目录后，上一份的保存和新建就不再提。 */
  notices: Partial<Record<FileKind | "save" | "new" | "pack" | "island", Notice>>;
  /** 现在用的岛。启动时还没读完则为 null。 */
  island: IslandState | null;
  /** 岛上有没写入文件的改动。 */
  unsaved: boolean;
  /** 现在这份蓝图上次保存的时刻。打开的文件不知道是什么时候存的，为 null。 */
  savedAt: Date | null;
  syncUncertain: boolean;
  question: UnsavedQuestion | null;
  assetPack: AssetPackSource | null;
  /** 后端可能还记着一个素材包，即使它现在不能用。 */
  packRemembered: boolean;
  /** 正在读取上次的素材目录、蓝图和素材包，期间其他操作照常可用。 */
  restoring: boolean;
  /** 恢复上次内容的命令没有执行成功。 */
  restoreFailed: Extract<Notice, { type: "crashed" }> | null;
  /** 没有成功时返回原因；用户在提示里选择返回时算取消。 */
  open: (kind: FileKind) => Promise<Notice | undefined>;
  save: () => Promise<Notice | undefined>;
  /** 放下当前蓝图，改为编辑这份新规划。不传时用当前目录在现在用的岛上新建。 */
  newPlan: (plan?: Plan) => Promise<Notice | undefined>;
  /** 选一份扫描结果，并进自己的岛数据。 */
  addIslandScan: () => Promise<Notice | undefined>;
  /** 清空自己的岛数据，回到默认岛。 */
  clearIsland: () => Promise<Notice | undefined>;
  chooseAssetPack: () => Promise<Notice | undefined>;
  /** 换回默认外观，下次启动也不再读取。 */
  dropAssetPack: () => Promise<Notice | undefined>;
}

const EMPTY: Workspace = { catalog: null, blueprint: null };
const CANCELLED: Notice = { type: "cancelled" };
const crashed = (error: unknown) => ({ type: "crashed", detail: String(error) }) satisfies Notice;
/** 只有弹出对话框的命令才会取消。 */
const settled = (outcome: IslandOutcome) =>
  outcome.status === "cancelled" ? crashed(outcome.status) : outcome;
const never = () => () => {};

/**
 * 当前打开的素材目录、蓝图和编辑会话。岛、票签和信纸共用这一份：
 * 已保存的内容以 Rust 端为准，会话里只多出还没保存的改动。
 */
export function useWorkspace(): WorkspaceState {
  const [available] = useState(hasBackend);
  const [workspace, setWorkspace] = useState(EMPTY);
  const [editor, setEditor] = useState<EditorState>({ session: null, blocked: null });
  const [savedAt, setSavedAt] = useState<Date | null>(null);
  const [island, setIsland] = useState<IslandState | null>(null);
  const [busy, setBusy] = useState<WorkspaceState["busy"]>(available ? "start" : null);
  const [notices, setNotices] = useState<WorkspaceState["notices"]>({});
  const [question, setQuestion] = useState<UnsavedQuestion | null>(null);
  const [assetPack, setAssetPack] = useState<AssetPackSource | null>(null);
  const [packRemembered, setPackRemembered] = useState(false);
  const [restoring, setRestoring] = useState(available);
  const [restoreFailed, setRestoreFailed] = useState<WorkspaceState["restoreFailed"]>(null);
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
    /** 显示过几次后端的内容。用来发现等待期间有没有别的操作改过。 */
    let shows = 0;
    /** 用户自己选过或停用过素材包，晚到的恢复结果不再生效。 */
    let packChosen = false;
    /** 界面上已经有的内容。 */
    let shown = { catalog: false, blueprint: false };
    /** 后端有、界面上还没有。用户正在做的改动不能被晚到的内容换掉。 */
    const lacks = ({ catalog, blueprint }: { catalog: unknown; blueprint: unknown }) =>
      !current.current?.state.dirty && ((!!catalog && !shown.catalog) || (!!blueprint && !shown.blueprint));
    /** 现在用的岛，与界面上的 `island` 相同。 */
    let land: IslandState["land"] = null;
    let preset: ReturnType<typeof readPreset> | undefined;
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
    const note = (changed: WorkspaceState["notices"]) => setNotices((all) => ({ ...all, ...changed }));
    /** 做一件文件操作，记下结果。 */
    const noted = async (what: FileKind | "save" | "new", work: () => Promise<Notice | undefined>) => {
      // 被正在进行的操作挡住时什么都没发生，不能说成没有选择文件。
      if (running) return CANCELLED;
      const notice = await exclusive(work);
      note({ [what]: notice });
      return notice;
    };
    const show = ({ workspace, editor }: Snapshot, state?: EditorState) => {
      shows++;
      shown = { catalog: workspace.catalog !== null, blueprint: workspace.blueprint !== null };
      setWorkspace(workspace);
      setEditor(state ?? startEditing(editor, land));
      setSavedAt(null);
      note({ save: undefined, new: undefined });
    };

    const write = async (): Promise<Notice | undefined> => {
      const session = current.current;
      if (!session) return CANCELLED;
      setBusy("save");
      const { revision } = session.state;
      const outcome = await saveBlueprint(session.exportBlueprint());
      if (outcome.status === "failed") return { type: "failed", failure: outcome.failure };
      if (outcome.status === "cancelled") return CANCELLED;
      setWorkspace(outcome.workspace);
      setSavedAt(new Date());
      note({ save: undefined });
      // 等待期间又改过的内容不在这份文件里。
      if (session.state.revision === revision) session.markExported();
      return undefined;
    };

    /** 返回 false 时必须放弃接下来的操作。保存失败或取消后继续询问。 */
    const mayDiscard = async (): Promise<boolean> => {
      let problem: Notice | undefined;
      const from = document.activeElement;
      while (current.current?.state.dirty) {
        const choice = await new Promise<UnsavedChoice>((answer) => setQuestion({ problem, from, answer }));
        setQuestion(null);
        if (choice === "cancel") return false;
        if (choice === "discard") return true;
        const failure = await write().catch(crashed);
        setBusy(null);
        problem = failure?.type === "cancelled" ? undefined : failure;
      }
      return true;
    };

    const useIsland = async (outcome: Parameters<typeof layLand>[1]) => {
      preset ??= readPreset(loadPreset);
      const next = layLand(await preset, outcome);
      land = next.land;
      setIsland(next);
    };
    /** 改动自己的岛数据，再把当前内容放到新的地形上。 */
    const changeIsland = async (work: () => Promise<IslandOutcome>) => {
      if (running) return CANCELLED;
      const notice = await exclusive(async () => {
        if (!(await mayDiscard())) return CANCELLED;
        setBusy("island");
        const outcome = await work();
        if (outcome.status === "failed") return { type: "failed", failure: outcome.failure };
        if (outcome.status === "cancelled") return CANCELLED;
        await useIsland(outcome);
        show(await getSnapshot());
        return undefined;
      });
      setNotices((all) => ({ ...all, island: notice }));
      return notice;
    };

    /** 换素材包，并留下结果说明。失败时原来的素材包不变。 */
    const changePack = async (work: () => Promise<Notice | undefined>) => {
      if (running) return CANCELLED;
      const notice = await exclusive(() => {
        setBusy("pack");
        return work();
      });
      if (!notice) {
        packChosen = true;
        setRestoreFailed(null);
      }
      // 取消不解决原来的问题，说明要留着。
      setNotices((all) => {
        const unsolved = notice?.type === "cancelled" && all.pack && all.pack.type !== "cancelled";
        return unsolved ? all : { ...all, pack: notice };
      });
      return notice;
    };

    return {
      show,
      open: (kind: FileKind) =>
        noted(kind, async () => {
          if (!(await mayDiscard())) return CANCELLED;
          setBusy(kind);
          const outcome = await openFile(kind);
          if (outcome.status === "failed") return { type: "failed", failure: outcome.failure };
          if (outcome.status === "cancelled") return CANCELLED;
          show(outcome.snapshot);
          if (kind === "catalog") setRestoreFailed(null);
          return undefined;
        }),
      save: () => noted("save", write),
      newPlan: (plan?: Plan) =>
        noted("new", async () => {
          if (!(await mayDiscard())) return CANCELLED;
          setBusy("new");
          const snapshot = await closeBlueprint();
          show(snapshot, plan && editPlan(plan, land));
          return undefined;
        }),
      /** 启动时读取用户自己的岛数据。读不出来也不抛出，由界面说明。 */
      loadIsland: async () => useIsland(await readMyIsland().then(settled).catch(crashed)),
      addIslandScan: () => changeIsland(addIslandScan),
      clearIsland: () => changeIsland(clearMyIsland),
      chooseAssetPack: () =>
        changePack(async () => {
          try {
            const id = await openAssetPack();
            if (id === null) return CANCELLED;
            const source = packSource(id);
            const reason = await unusable(source);
            if (reason) return reason;
            await keepAssetPack(id);
            setAssetPack(source);
            setPackRemembered(true);
            return undefined;
          } catch (code) {
            // 后端以错误码拒绝，其余是命令本身没有执行成功。
            if (typeof code !== "string") throw code;
            return { type: "failed", failure: { fileName: "", code, detail: "" } };
          }
        }),
      dropAssetPack: () =>
        changePack(async () => {
          await closeAssetPack();
          setAssetPack(null);
          setPackRemembered(false);
          return undefined;
        }),
      /** 读取上次的内容可能很慢，放在界面可用之后进行。 */
      restore: async (stale: () => boolean) => {
        const recent = await restoreRecent();
        // 后端已经换上目录和蓝图，界面还是启动时的样子。等待期间又有变化时重新取一次。
        while (!stale() && lacks(recent)) {
          const seen = shows;
          const snapshot = await getSnapshot();
          if (stale() || seen !== shows) continue;
          if (lacks(snapshot.workspace)) show(snapshot);
          break;
        }
        const problem = (kind: FileKind | "pack"): Notice | undefined => {
          const failure = recent.problems.find((p) => p.kind === kind)?.failure;
          return failure && { type: "failed", failure };
        };
        if (stale()) return;
        for (const kind of ["catalog", "blueprint"] as const) {
          const notice = problem(kind);
          if (notice && !shown[kind]) note({ [kind]: notice });
        }
        if (packChosen) return;
        const source = recent.pack === null ? null : packSource(recent.pack);
        const pack = source ? await unusable(source) : problem("pack");
        if (stale() || packChosen) return;
        setPackRemembered(source !== null || pack !== undefined);
        if (pack) note({ pack });
        else setAssetPack(source);
      },
    };
  }, []);

  useEffect(() => {
    if (!available) return;
    let stale = false;
    // 先有地形再显示内容，免得岛一铺开就换一次。
    actions
      .loadIsland()
      .then(getSnapshot)
      .then((snapshot) => !stale && actions.show(snapshot))
      .catch((error: unknown) => {
        if (!stale) setNotices({ catalog: crashed(error) });
      })
      .finally(() => !stale && setBusy(null))
      .then(() => actions.restore(() => stale))
      .catch((error: unknown) => {
        if (stale) return;
        setRestoreFailed(crashed(error));
        // 不知道后端还记着什么，仍要给出停用的办法。
        setPackRemembered(true);
      })
      .finally(() => !stale && setRestoring(false));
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

  const { open, save, newPlan, chooseAssetPack, dropAssetPack, clearIsland } = actions;
  return {
    ...editor,
    available,
    workspace,
    busy,
    notices,
    island,
    unsaved,
    savedAt,
    syncUncertain,
    question,
    assetPack,
    packRemembered,
    restoring,
    restoreFailed,
    open,
    save,
    newPlan,
    addIslandScan: actions.addIslandScan,
    clearIsland,
    chooseAssetPack,
    dropAssetPack,
  };
}

/** 清单不能用时返回原因。格式规则只在编辑器组件里有一份。 */
async function unusable(source: AssetPackSource): Promise<Notice | undefined> {
  try {
    await readPack(source);
    return undefined;
  } catch (error) {
    return { type: "unusable", reason: messageOf(error) };
  }
}

function packSource(pack: number): AssetPackSource {
  return {
    async read(path, options) {
      try {
        return new Blob([await readAssetPackFile(pack, path, options?.maxBytes)]);
      } catch (code) {
        if (code === "file_not_found") return null;
        const message = `${issueMessage(String(code)).title}：${path}`;
        if (code === "file_too_large" || code === "pack_path_forbidden") {
          throw new PackError(message);
        }
        throw new Error(message);
      }
    },
  };
}
