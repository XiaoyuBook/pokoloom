import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { type AssetPackSource, type EditorSession, messageOf, readPack } from "../core";
import { IslandView } from "../render/IslandView";
import { type AssetPack, disposePack, loadAssetPack } from "../render/packLoader";
import { QUALITY_CHOICES, QUALITY_LABEL, type QualityChoice, type TierName, isQualityChoice } from "../render/Quality";
import { History, StatusBar, ToolRail, Whereabouts } from "./Bars";
import { NewPlanDialog, PackReport } from "./Dialogs";
import { Hand, Hotbar, Message } from "./Dock";
import { type EditorHost, browserHost } from "./host";
import { Icon } from "./Icon";
import { onKeyDown, onKeyUp } from "./keys";
import { PlaceLabels, ProblemBubble } from "./Labels";
import { LayerStaff } from "./LayerStaff";
import { MiniMap } from "./MiniMap";
import { SurveyLegend } from "./Survey";
import { Palette } from "./Palette";
import { insetsOf, useNarrow } from "./layout";
import { useSession } from "./useSession";

export interface IslandEditorProps {
  /** 会话由外部持有：组件卸载再挂载后，计划和撤销记录仍在。 */
  session: EditorSession;
  host?: EditorHost;
  /** 初始素材包。用户仍可在界面里另选。 */
  assetPack?: AssetPackSource | null;
}

/** 上次选的画质记在浏览器里，下次打开还是它。读不到、写不了（例如禁用了存储）就当没选过。 */
const QUALITY_KEY = "pokoloom.island.quality";
function recallQuality(): QualityChoice {
  try {
    const saved = localStorage.getItem(QUALITY_KEY);
    return isQualityChoice(saved) ? saved : "auto";
  } catch {
    return "auto";
  }
}
/** 镜头速度：按键移动、转动、滚轮缩放都按这个倍数算。 */
const PACES = [
  ["slowest", "很慢", 0.3],
  ["slow", "慢", 0.55],
  ["normal", "标准", 1],
  ["fast", "快", 1.6],
] as const;
type PaceName = (typeof PACES)[number][0];
const PACE_KEY = "pokoloom.island.pace";
const isPace = (name: unknown): name is PaceName => PACES.some(([known]) => known === name);
function recallPace(): PaceName {
  try {
    const saved = localStorage.getItem(PACE_KEY);
    return isPace(saved) ? saved : "normal";
  } catch {
    return "normal";
  }
}
function rememberPace(name: PaceName): void {
  try {
    if (name === "normal") localStorage.removeItem(PACE_KEY);
    else localStorage.setItem(PACE_KEY, name);
  } catch {
    // 存不了就只在这一次有效。
  }
}
function rememberQuality(choice: QualityChoice): void {
  try {
    if (choice === "auto") localStorage.removeItem(QUALITY_KEY);
    else localStorage.setItem(QUALITY_KEY, choice);
  } catch {
    // 记不下来不影响这一次使用。
  }
}

export function markExportedIfCurrent(session: EditorSession, revision: number, saved: boolean): void {
  if (saved && session.state.revision === revision) session.markExported();
}

/** 编辑器的三维岛屿与四周的工具。俯瞰时只留地名和提示，进了地块工具才出现。 */
export function IslandEditor({ session, host = browserHost, assetPack = null }: IslandEditorProps) {
  const frame = useRef<HTMLDivElement>(null);
  const viewport = useRef<HTMLDivElement>(null);
  const newPlan = useRef<HTMLDialogElement>(null);
  const modalHold = useRef<(() => void) | null>(null);
  const modalOpening = useRef(false);
  const releaseModalHold = () => {
    const release = modalHold.current;
    modalHold.current = null;
    release?.();
  };
  useEffect(() => () => releaseModalHold(), []);
  const [view, setView] = useState<IslandView | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [source, setSource] = useState<AssetPackSource | null>(assetPack);
  const [given, setGiven] = useState(assetPack);
  const [pack, setPack] = useState<AssetPack | null>(null);
  const [report, setReport] = useState(true);
  /** 物件列表开着还是收着。没有手动开关过时，窄窗口收起，其余打开。 */
  const [items, setItems] = useState<boolean | null>(null);
  const [greenery, setGreenery] = useState(true);
  const [quality, setQuality] = useState(recallQuality);
  const [pace, setPace] = useState(recallPace);
  /** 现在实际用的是哪一档，自动时显示出来。 */
  const [tier, setTier] = useState<TierName | null>(null);
  /** 焦点是用 Tab 移到画面上的。平时按快捷键不必框出整个画面。 */
  const [tabbed, setTabbed] = useState(false);
  const narrow = useNarrow(frame);
  const itemsOpen = items ?? !narrow;

  const building = useSession(session, (s) => s.plot !== null);
  const tool = useSession(session, (s) => s.tool);
  const snap = useSession(session, (s) => s.snap);
  const catalog = useSession(session, (s) => s.plan.catalog);
  const planted = useSession(session, (s) => s.plan.terrain.decor.length > 0);

  if (assetPack !== given) {
    setGiven(assetPack);
    setSource(assetPack);
  }

  useEffect(() => {
    let created: IslandView;
    try {
      created = new IslandView(viewport.current!, session, { quality });
    } catch (cause) {
      setFailure(messageOf(cause));
      return;
    }
    setFailure(null);
    setView(created);
    return () => {
      setView(null);
      created.dispose();
    };
  }, [session]);

  useLayoutEffect(() => {
    if (!view || !frame.current) return;
    const measure = () => view.setInsets(insetsOf(frame.current!));
    measure();
    const watch = new ResizeObserver(measure);
    watch.observe(frame.current);
    return () => watch.disconnect();
  }, [view, building, itemsOpen, snap]);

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
      view?.setPack(null);
      if (loaded) disposePack(loaded);
    };
  }, [source, catalog, session, view]);
  useEffect(() => view?.setPack(pack), [pack, view]);
  useEffect(() => view?.setGreenery(greenery), [greenery, view]);
  useEffect(() => view?.setQuality(quality), [quality, view]);
  useEffect(() => view?.setPace(PACES.find(([name]) => name === pace)![2]), [pace, view]);
  useEffect(() => view?.watchQuality(setTier), [view]);

  useEffect(() => {
    // 焦点没有落在任何控件上时，按键也算画面的。按钮用完就消失或停用，或者点了面板的空白处，都会这样。
    const down = (e: KeyboardEvent) => {
      if (e.target !== document.body) return;
      // 外层把编辑器设为不可操作，或者有对话框开着。
      const blocked = frame.current?.closest("[inert]") || document.querySelector("dialog[open]");
      if (!blocked) onKeyDown(e, session, view, true);
    };
    const up = (e: KeyboardEvent) => onKeyUp(e, view);
    document.addEventListener("keydown", down);
    document.addEventListener("keyup", up);
    return () => {
      document.removeEventListener("keydown", down);
      document.removeEventListener("keyup", up);
    };
  }, [session, view]);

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
  const startNew = () => {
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
  };

  // 按下的按钮随界面一起消失，焦点交给画面，用 Tab 时从这里接着走。
  const focusView = () => viewport.current?.focus({ preventScroll: true });
  const visit = (x: number, z: number) => {
    session.enterPlot(x, z);
    focusView();
  };
  const leave = () => {
    session.leavePlot();
    focusView();
  };

  const away = building ? undefined : "";
  const icons = pack?.icons ?? null;
  return (
    <div
      className="pl-island"
      onKeyDown={(e) => onKeyDown(e, session, view, e.target === viewport.current)}
    >
      <div className="pl-island-frame" ref={frame} data-overview={building ? undefined : ""}>
        <main className="pl-stage">
          <div
            ref={viewport}
            className="pl-viewport"
            tabIndex={0}
            role="application"
            aria-label={
              building
                ? "建造画面。方向键移动光标，回车放置，R 旋转，PageUp 和 PageDown 换层，Esc 回到全岛"
                : "全岛画面。点一处地方去那里建造"
            }
            data-tool={building ? tool : undefined}
            data-tabbed={tabbed || undefined}
            onKeyUp={(e) => e.key === "Tab" && setTabbed(true)}
            onPointerDown={() => setTabbed(false)}
            onBlur={() => setTabbed(false)}
          />
          {view && (
            <div className="pl-pins">
              {!building && <PlaceLabels session={session} view={view} onVisit={visit} />}
              <div role="status">
                <ProblemBubble session={session} view={view} />
              </div>
            </div>
          )}
          {failure !== null && (
            <div className="pl-failure" role="alert">
              <h3>无法显示三维画面</h3>
              <p>请检查是否启用了硬件加速。规划没有丢失，仍可保存。</p>
              <p className="pl-muted">{failure}</p>
            </div>
          )}
        </main>

        <header className="pl-top" data-edge="top">
          <Whereabouts session={session} onLeave={leave} />
          <History session={session} />
          <SurveyLegend session={session} onVisit={visit} />
          <div className="pl-group" role="group" aria-label="文件">
            <button type="button" className="pl-button" title="新建规划" onClick={startNew}>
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

        <div className="pl-left" data-edge="left" data-away={away} inert={!building}>
          <ToolRail
            session={session}
            itemsOpen={itemsOpen}
            onItems={() => setItems(!itemsOpen)}
          />
          <div className="pl-items" hidden={!itemsOpen}>
            <Palette
              session={session}
              icons={icons}
              view={view}
              onChoose={() => {
                if (narrow) setItems(false);
              }}
            />
          </div>
        </div>

        <div className="pl-right" data-edge="right" data-away={away}>
          {building && <MiniMap session={session} view={view} onVisit={visit} />}
          <div className="pl-group pl-camera" role="group" aria-label="视角">
            <button
              type="button"
              className="pl-button"
              title="复位视角（Home）。右键拖动转动，中键拖动或 W A S D 平移，滚轮缩放"
              onClick={() => view?.resetCamera()}
            >
              <Icon name="home" />
              <span>复位</span>
            </button>
            <button
              type="button"
              className="pl-button"
              title="从正上方看（T）"
              onClick={() => view?.topView()}
            >
              <Icon name="top" />
              <span>俯视</span>
            </button>
            {planted && (
              <button
                type="button"
                className="pl-button"
                title="岛上的草木是示意的，挡住视线时可以隐藏"
                aria-pressed={greenery}
                onClick={() => setGreenery(!greenery)}
              >
                <Icon name={greenery ? "tree" : "bare"} />
                <span>草木</span>
              </button>
            )}
          </div>
          <label
            className="pl-group pl-quality"
            title="画质。自动：按这台电脑画得快慢自己调，卡了降一档，顺了再升回去。也可以固定在某一档。"
          >
            <span>画质</span>
            <span className="pl-select">
              <select
                className="pl-input"
                aria-label="画质"
                value={quality}
                onChange={(e) => {
                  const choice = isQualityChoice(e.target.value) ? e.target.value : "auto";
                  setQuality(choice);
                  rememberQuality(choice);
                }}
              >
                {QUALITY_CHOICES.map((choice) => (
                  <option key={choice} value={choice}>
                    {choice === "auto" && quality === "auto" && tier
                      ? `自动 · ${QUALITY_LABEL[tier]}`
                      : QUALITY_LABEL[choice]}
                  </option>
                ))}
              </select>
              <Icon name="down" />
            </span>
          </label>
          <label
            className="pl-group pl-quality"
            title="镜头速度。按键平移、转动、飞行，鼠标转动，滚轮缩放和升降都跟着变快或变慢。"
          >
            <span>镜头</span>
            <span className="pl-select">
              <select
                className="pl-input"
                aria-label="镜头速度"
                value={pace}
                onChange={(e) => {
                  const name = isPace(e.target.value) ? e.target.value : "normal";
                  setPace(name);
                  rememberPace(name);
                }}
              >
                {PACES.map(([name, label]) => (
                  <option key={name} value={name}>
                    {label}
                  </option>
                ))}
              </select>
              <Icon name="down" />
            </span>
          </label>
          {building && <LayerStaff session={session} />}
        </div>

        <div className="pl-dock" data-edge="bottom">
          <Message session={session} />
          {building ? (
            <>
              <Hand session={session} />
              <Hotbar session={session} icons={icons} view={view} />
            </>
          ) : (
            failure === null && <p className="pl-invite">点岛上任意一处，去那里建造</p>
          )}
        </div>

        {pack && report && (
          <PackReport pack={pack} session={session} onClose={() => setReport(false)} />
        )}
        <StatusBar session={session} />
        <NewPlanDialog
          session={session}
          dialog={newPlan}
          onClose={releaseModalHold}
          land={host.land}
          onCreate={host.newPlan && ((plan) => void run("新建", () => host.newPlan!(plan)))}
        />
      </div>
    </div>
  );
}
