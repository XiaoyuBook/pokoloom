import { type KeyboardEvent, useEffect, useRef, useState } from "react";
import {
  type AssetPackSource,
  type EditorSession,
  type Tool,
  messageOf,
  readPack,
  vec,
} from "../core";
import { IslandView } from "../render/IslandView";
import { type AssetPack, disposePack, loadAssetPack } from "../render/packLoader";
import { type EditorHost, browserHost } from "./host";
import { Icon } from "./Icon";
import { LayerStaff } from "./LayerStaff";
import { Palette } from "./Palette";
import { Message, NewPlanDialog, PackReport, SelectionPanel, StatusBar } from "./Panels";
import { useSession } from "./useSession";

export interface IslandEditorProps {
  /** 会话由外部持有：组件卸载再挂载后，计划和撤销记录仍在。 */
  session: EditorSession;
  host?: EditorHost;
  /** 初始素材包。用户仍可在界面里另选。 */
  assetPack?: AssetPackSource | null;
}

const TOOLS: [Tool, "select" | "place" | "area", string, string][] = [
  ["select", "select", "选择", "V"],
  ["place", "place", "放置", "B"],
  ["area", "area", "区域", "G"],
];

export function markExportedIfCurrent(session: EditorSession, revision: number, saved: boolean): void {
  if (saved && session.state.revision === revision) session.markExported();
}

export function IslandEditor({ session, host = browserHost, assetPack = null }: IslandEditorProps) {
  const viewport = useRef<HTMLDivElement>(null);
  const view = useRef<IslandView | null>(null);
  const newPlan = useRef<HTMLDialogElement>(null);
  const modalHold = useRef<(() => void) | null>(null);
  const modalOpening = useRef(false);
  const releaseModalHold = () => {
    const release = modalHold.current;
    modalHold.current = null;
    release?.();
  };
  useEffect(() => () => releaseModalHold(), []);
  const [source, setSource] = useState<AssetPackSource | null>(assetPack);
  const [given, setGiven] = useState(assetPack);
  const [pack, setPack] = useState<AssetPack | null>(null);
  const [report, setReport] = useState(true);
  const [failure, setFailure] = useState<string | null>(null);
  const [drawer, setDrawer] = useState(false);

  const tool = useSession(session, (s) => s.tool);
  const repeat = useSession(session, (s) => s.repeat);
  const selected = useSession(session, (s) => s.selection.size);
  const empty = useSession(session, (s) => s.plan.pieces.size === 0 && !s.corner);
  const catalog = useSession(session, (s) => s.plan.catalog);
  useSession(session, (s) => s.revision);

  if (assetPack !== given) {
    setGiven(assetPack);
    setSource(assetPack);
  }

  useEffect(() => {
    let created: IslandView;
    try {
      created = new IslandView(viewport.current!, session);
    } catch (cause) {
      setFailure(messageOf(cause));
      return;
    }
    setFailure(null);
    view.current = created;
    return () => {
      view.current = null;
      created.dispose();
    };
  }, [session]);

  useEffect(() => {
    let stale = false;
    let loaded: AssetPack | null = null;
    if (source) {
      const wanted = new Set([...catalog.placeables.values()].map((p) => p.assetKey));
      loadAssetPack(source, wanted).then(
        (result) => {
          if (stale) return disposePack(result);
          loaded = result;
          setPack(result);
          setReport(true);
        },
        (cause: unknown) => {
          if (!stale) session.notify("error", `素材包没有载入：${messageOf(cause)}`);
        },
      );
    }
    return () => {
      stale = true;
      setPack(null);
      // 画面先换回默认外观，再释放素材。
      view.current?.setPack(null);
      if (loaded) disposePack(loaded);
    };
  }, [source, catalog, session]);
  useEffect(() => view.current?.setPack(pack), [pack, session]);

  const run = async (label: string, action: () => Promise<unknown>) => {
    try {
      await action();
    } catch (cause) {
      session.notify("error", `${label}失败：${messageOf(cause)}`);
    }
  };
  const importFile = () =>
    run("打开", async () => {
      const text = await host.openBlueprint();
      if (text !== null) session.importBlueprint(text);
    });
  const exportFile = () =>
    run("保存", async () => {
      const revision = session.state.revision;
      const source = session.exportBlueprint();
      markExportedIfCurrent(session, revision, await host.saveBlueprint(source));
    });
  const choosePack = () =>
    run("选择素材包", async () => {
      const next = await host.openAssetPack();
      if (!next) return;
      // 清单不能用时，原来的素材包继续使用。
      await readPack(next);
      setSource(next);
    });

  const onKeyDown = (e: KeyboardEvent) => {
    const target = e.target as HTMLElement;
    if (target.closest("input, textarea, select, dialog")) return;
    const key = e.key.toLowerCase();
    const inView = target === viewport.current;
    const handled = (() => {
      if (e.ctrlKey || e.metaKey) {
        if (key === "z") return e.shiftKey ? session.redo() : session.undo();
        if (key === "y") return session.redo();
        if (key === "a") return session.selectVisible();
        return false;
      }
      if (e.altKey) return false;
      const { layer } = session.state;
      switch (key) {
        case "v":
          return session.setTool("select");
        case "b":
          return session.setTool("place");
        case "g":
          return session.setTool("area");
        case "r":
          return session.rotate(e.shiftKey ? -1 : 1);
        case "delete":
        case "backspace":
          return session.removeSelected();
        case "escape":
          return session.cancel();
        case "pageup":
        case "pagedown": {
          const step = key === "pageup" ? 1 : -1;
          if (e.shiftKey && selected > 0) return session.nudge(vec(0, step, 0));
          return session.setLayer(layer + step);
        }
        case "t":
          return view.current?.topView();
        case "home":
          return view.current?.resetCamera();
        case "q":
        case "e":
          return view.current?.orbit(key === "q" ? 0.2 : -0.2, 0);
        case "+":
        case "=":
          return view.current?.zoom(0.85);
        case "-":
          return view.current?.zoom(1.18);
      }
      if (!inView) return false;
      if (key === "enter" || key === " ") return confirmAtCursor(session);
      if (!view.current) return false;
      const { right, down } = view.current.screenAxes();
      const flip = (v: typeof right) => vec(0 - v.x, 0, 0 - v.z);
      switch (key) {
        case "arrowright":
          return session.nudge(right);
        case "arrowleft":
          return session.nudge(flip(right));
        case "arrowdown":
          return session.nudge(down);
        case "arrowup":
          return session.nudge(flip(down));
      }
      return false;
    })();
    if (handled !== false) e.preventDefault();
  };

  return (
    <div className="pl-island" onKeyDown={onKeyDown}>
      <div className="pl-island-frame" data-drawer={drawer || undefined}>
        <header className="pl-toolbar" role="toolbar" aria-label="编辑工具">
          <button
            type="button"
            className="pl-button pl-drawer-toggle"
            aria-expanded={drawer}
            title="物件列表"
            onClick={() => setDrawer(!drawer)}
          >
            <Icon name="list" />
            <span>物件</span>
          </button>
          <div className="pl-group" role="group" aria-label="工具">
            {TOOLS.map(([value, icon, label, key]) => (
              <button
                key={value}
                type="button"
                className="pl-button"
                aria-pressed={tool === value}
                title={`${label}（${key}）`}
                onClick={() => session.setTool(value)}
              >
                <Icon name={icon} />
                <span>{label}</span>
              </button>
            ))}
          </div>
          {tool === "area" && (
            <label className="pl-repeat">
              叠放
              <input
                className="pl-input pl-num"
                type="number"
                min={1}
                value={repeat}
                onChange={(e) => session.setRepeat(e.target.valueAsNumber)}
              />
              层
            </label>
          )}
          <div className="pl-group" role="group" aria-label="修改">
            <button
              type="button"
              className="pl-button"
              title="顺时针旋转 90°（R）"
              disabled={tool === "select" && selected === 0}
              onClick={() => session.rotate()}
            >
              <Icon name="rotate" />
              <span>旋转</span>
            </button>
            <button
              type="button"
              className="pl-button"
              title="从规划中删除（Delete）"
              disabled={selected === 0}
              onClick={() => session.removeSelected()}
            >
              <Icon name="remove" />
              <span>从规划中删除</span>
            </button>
          </div>
          <div className="pl-group" role="group" aria-label="历史">
            <button
              type="button"
              className="pl-button"
              aria-label="撤销"
              title="撤销（Ctrl+Z）"
              disabled={!session.canUndo}
              onClick={() => session.undo()}
            >
              <Icon name="undo" />
            </button>
            <button
              type="button"
              className="pl-button"
              aria-label="重做"
              title="重做（Ctrl+Shift+Z）"
              disabled={!session.canRedo}
              onClick={() => session.redo()}
            >
              <Icon name="redo" />
            </button>
          </div>
          <div className="pl-group pl-files" role="group" aria-label="文件">
            <button
              type="button"
              className="pl-button"
              title="新建规划"
              onClick={() => {
                if (modalOpening.current || newPlan.current?.open) return;
                modalOpening.current = true;
                void run("新建", async () => {
                  try {
                    const release = await host.beforeModal?.();
                    const dialog = newPlan.current;
                    if (!dialog || dialog.open || !dialog.isConnected) {
                      release?.();
                      return;
                    }
                    releaseModalHold();
                    modalHold.current = release ?? null;
                    try {
                      dialog.showModal();
                    } catch (cause) {
                      releaseModalHold();
                      throw cause;
                    }
                  } finally {
                    modalOpening.current = false;
                  }
                });
              }}
            >
              <Icon name="create" />
              <span>新建</span>
            </button>
              <button type="button" className="pl-button" title="打开蓝图" onClick={importFile}>
              <Icon name="open" />
              <span>打开</span>
            </button>
              <button type="button" className="pl-button" title="保存蓝图" onClick={exportFile}>
              <Icon name="save" />
              <span>保存</span>
            </button>
            <button
              type="button"
              className="pl-button"
              title="选择素材包文件夹（实验功能）"
              onClick={choosePack}
            >
              <Icon name="pack" />
              <span>素材包</span>
            </button>
          </div>
        </header>

        <div className="pl-side">
          <Palette
            session={session}
            icons={pack?.icons ?? null}
            onChoose={() => setDrawer(false)}
          />
          <SelectionPanel session={session} />
        </div>

        <main className="pl-stage">
          <div
            ref={viewport}
            className="pl-viewport"
            tabIndex={0}
            role="application"
            aria-label="三维网格。方向键移动光标，回车放置，R 旋转，PageUp 和 PageDown 换层"
            data-tool={tool}
          />
          {failure !== null && (
            <div className="pl-failure" role="alert">
              <h3>无法显示三维画面</h3>
              <p>请检查是否启用了硬件加速。规划没有丢失，仍可保存。</p>
              <p className="pl-muted">{failure}</p>
            </div>
          )}
          {empty && failure === null && (
            <p className="pl-hint">
              {tool === "area" ? "选好物件，在网格上拖出一块区域" : "选好物件，点击网格放下第一块"}
            </p>
          )}
          <div className="pl-camera" role="group" aria-label="视角">
            <button
              type="button"
              className="pl-button"
              title="复位视角（Home）。右键拖动转动，中键拖动平移，滚轮缩放"
              onClick={() => view.current?.resetCamera()}
            >
              <Icon name="home" />
              <span>复位</span>
            </button>
            <button
              type="button"
              className="pl-button"
              title="俯视（T）"
              onClick={() => view.current?.topView()}
            >
              <Icon name="top" />
              <span>俯视</span>
            </button>
          </div>
          {pack && report && (
            <PackReport pack={pack} session={session} onClose={() => setReport(false)} />
          )}
          <Message session={session} />
        </main>

        <LayerStaff session={session} />
        <StatusBar session={session} />
        <NewPlanDialog
          session={session}
          dialog={newPlan}
          onClose={releaseModalHold}
          onCreate={host.newPlan && ((plan) => void run("新建", () => host.newPlan!(plan)))}
        />
      </div>
    </div>
  );
}

/** 键盘确认：区域工具第一次定起点，第二次落下；选择工具选中光标处的物件。 */
function confirmAtCursor(session: EditorSession): void {
  const { tool, cursor, corner, plan } = session.state;
  if (!cursor) return;
  if (tool === "select" && !corner) {
    const piece = plan.pieceAt(cursor);
    session.select(piece ? [piece.id] : []);
  } else if (tool === "area" && !corner) {
    session.startArea(cursor);
  } else {
    session.apply();
  }
}
