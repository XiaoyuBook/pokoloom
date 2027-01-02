import { type ReactNode, useEffect, useLayoutEffect, useRef, useState } from "react";
import { type AssetPackSource, type EditorSession, messageOf } from "../core";
import { Icon } from "../paper";
import { IslandView } from "../render/IslandView";
import { type AssetPack, disposePack, loadAssetPack } from "../render/packLoader";
import { QUALITY_CHOICES, QUALITY_LABEL, type QualityChoice, type TierName, isQualityChoice } from "../render/Quality";
import { Hand, History, Hotbar, Message } from "./Dock";
import { Files } from "./Files";
import { type EditorHost, type PlacingHost, browserHost, browserPlacing } from "./host";
import { Items } from "./Items";
import { onKeyDown, onKeyUp } from "./keys";
import { PlaceLabels, ProblemBubble } from "./Labels";
import { LayerStaff } from "./LayerStaff";
import { insetsOf, keepClear, useRoom } from "./layout";
import { PackReport } from "./PackReport";
import { Palette } from "./Palette";
import { Place } from "./Place";
import { Placing } from "./Placing";
import { useSession } from "./useSession";

export interface IslandEditorProps {
  /** 会话由外部持有：组件卸载再挂载后，计划和撤销记录仍在。 */
  session: EditorSession;
  /** 左下角的新建、打开、保存怎么做，默认用浏览器的文件框。宿主有自己的入口时传 null，这几个按钮就不出现。 */
  host?: EditorHost | null;
  /**
   * 整栋落位怎么选蓝图、问施工规划、存落位。默认用浏览器的文件框（没有施工规划可问，所以确认不了）；传 null 不提供这个功能。
   * 只有会话所在的地带着自己核实过的岛数据时才出现。
   */
  placing?: PlacingHost | null;
  /** 初始素材包。用户仍可在界面里另选。 */
  assetPack?: AssetPackSource | null;
  /** 印在海面上的大字，多半是规划的名字。不传时用地形的名字。 */
  title?: string | undefined;
  night?: boolean;
  /** 整个编辑器被宿主缩小显示时的比例。小于 1 时只剩画面，不接受操作，画得也省一些。 */
  scale?: number;
  /**
   * 键盘现在归不归编辑器。宿主把键盘交给了别处（例如正在操作游戏主机）时传 false：
   * 漏过来的键不是按给编辑器的，快捷键都不响应。鼠标照常。
   */
  shortcuts?: boolean;
  /** 接在右侧视角按钮下面的东西，用 `ViewButton` 才排得整齐。 */
  extras?: ReactNode;
  /** 目录里一个物件也没有时，物件列表的位置写什么。 */
  emptyItems?: ReactNode;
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

/** 右侧直接印在画面上的按钮：图标在上，字在下。 */
export function ViewButton({
  icon,
  children,
  ...button
}: { icon: Parameters<typeof Icon>[0]["name"]; children: ReactNode } & Pick<
  React.ComponentProps<"button">,
  "title" | "onClick" | "aria-pressed" | "aria-label"
>) {
  return (
    <button type="button" className="pl-view-button pl-printed" {...button}>
      <Icon name={icon} />
      <span>{children}</span>
    </button>
  );
}

/** 样子和 `ViewButton` 一样，按下去是一张可以选的单子。`shown` 是现在写着的字。 */
function ViewChoice({
  icon,
  label,
  title,
  shown,
  value,
  options,
  onChoose,
}: {
  icon: Parameters<typeof Icon>[0]["name"];
  label: string;
  title: string;
  shown: string;
  value: string;
  options: readonly (readonly [value: string, label: string])[];
  onChoose: (value: string) => void;
}) {
  // 用鼠标选完就放掉焦点，不然接着按 W A S D 会当成在单子里找字。用键盘选的留在原处，还能接着换。
  const clicked = useRef(false);
  return (
    <label className="pl-view-button pl-view-choice pl-printed" title={title}>
      <Icon name={icon} />
      <span>{shown}</span>
      <select
        aria-label={label}
        value={value}
        onPointerDown={() => {
          clicked.current = true;
        }}
        onKeyDown={() => {
          clicked.current = false;
        }}
        onChange={(e) => {
          onChoose(e.target.value);
          if (clicked.current) e.target.blur();
        }}
      >
        {options.map(([option, text]) => (
          <option key={option} value={option}>
            {text}
          </option>
        ))}
      </select>
    </label>
  );
}

/** 编辑器的三维岛屿与四周的工具。俯瞰时只有海面上的岛名和地名，进了地块工具才出现。 */
export function IslandEditor({
  session,
  host = browserHost,
  placing = browserPlacing,
  assetPack = null,
  title,
  night = false,
  scale = 1,
  shortcuts = true,
  extras,
  emptyItems,
}: IslandEditorProps) {
  const frame = useRef<HTMLDivElement>(null);
  const viewport = useRef<HTMLDivElement>(null);
  const corner = useRef<HTMLDivElement>(null);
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
  const room = useRoom(frame);
  const wide = room === "wide";
  const itemsOpen = items ?? wide;

  const building = useSession(session, (s) => s.plot !== null);
  /** 整栋落位的面板开着，画面要给它让出右边。 */
  const placingOpen = useSession(session, (s) => s.building !== null);
  const tool = useSession(session, (s) => s.tool);
  const snap = useSession(session, (s) => s.snap);
  const catalog = useSession(session, (s) => s.plan.catalog);
  const terrain = useSession(session, (s) => s.plan.terrain);
  const name = title ?? terrain.name ?? "空白平台";
  const small = scale < 1;

  if (assetPack !== given) {
    setGiven(assetPack);
    setSource(assetPack);
  }

  // 昼夜和名字要在第一帧之前就定好，之后的变动由下面各自的 effect 处理。
  const first = useRef({ night, name });
  first.current = { night, name };
  useEffect(() => {
    let created: IslandView;
    try {
      created = new IslandView(viewport.current!, session, { quality });
    } catch (cause) {
      setFailure(messageOf(cause));
      return;
    }
    created.setNight(first.current.night);
    created.setTitle(first.current.name);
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
  }, [view, building, itemsOpen, snap, room, placingOpen]);
  useEffect(() => {
    if (!view) return;
    const tools = building && frame.current!.querySelector<HTMLElement>(".pl-tools");
    const taken = [corner.current!, ...(tools ? [tools] : [])].map((one) => keepClear(view, one));
    return () => {
      for (const free of taken) free();
    };
  }, [view, building]);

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
  useEffect(() => view?.setNight(night), [night, view]);
  useEffect(() => view?.setTitle(name), [name, view]);
  useEffect(() => view?.setScale(scale), [scale, view]);
  useEffect(() => view?.setQuality(quality), [quality, view]);
  useEffect(() => view?.setPace(PACES.find(([name]) => name === pace)![2]), [pace, view]);
  useEffect(() => view?.watchQuality(setTier), [view]);

  useEffect(() => {
    // 焦点没有落在任何控件上时，按键也算画面的。按钮用完就消失或停用，或者点了面板的空白处，都会这样。
    const down = (e: KeyboardEvent) => {
      if (!shortcuts || e.target !== document.body) return;
      // 编辑器缩成了小图，或者外层把它设为不可操作。
      if (!frame.current?.closest("[inert]")) onKeyDown(e, session, view, true);
    };
    // 松开一直听着：按住移动镜头时键盘归了别处，松手也要停下来。
    const up = (e: KeyboardEvent) => onKeyUp(e, view);
    document.addEventListener("keydown", down);
    document.addEventListener("keyup", up);
    return () => {
      document.removeEventListener("keydown", down);
      document.removeEventListener("keyup", up);
    };
  }, [session, view, shortcuts]);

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
      className="pl-island pl-paper"
      onKeyDown={(e) => shortcuts && onKeyDown(e, session, view, e.target === viewport.current)}
    >
      <div
        className="pl-island-frame"
        ref={frame}
        data-overview={building ? undefined : ""}
        data-small={small || undefined}
        inert={small}
      >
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

        <div ref={corner} className="pl-corner" data-edge={wide ? undefined : "top"} data-away={away} />
        <Place
          session={session}
          view={view}
          title={name}
          onVisit={visit}
          onLeave={leave}
        />

        <div
          className="pl-left"
          data-edge={wide && itemsOpen ? "left" : undefined}
          data-away={away}
          inert={!building}
        >
          <Items
            session={session}
            open={itemsOpen}
            edge={wide ? undefined : room === "slim" ? "top" : "left"}
            onToggle={() => setItems(!itemsOpen)}
          >
            {!session.canBuild && emptyItems !== undefined ? (
              <div className="pl-fold pl-items-empty">{emptyItems}</div>
            ) : (
              <Palette
                session={session}
                icons={icons}
                view={view}
                onChoose={() => {
                  if (!wide) setItems(false);
                }}
              />
            )}
          </Items>
        </div>

        <div className="pl-right">
          <div className="pl-right-stack" data-edge="right" data-away={away}>
            <div className="pl-camera" role="group" aria-label="视角">
              <ViewButton
                icon="home"
                title="复位视角（Home）。右键拖动转动，中键拖动或 W A S D 平移，滚轮缩放"
                onClick={() => view?.resetCamera()}
              >
                复位
              </ViewButton>
              <ViewButton icon="top" title="从正上方看（T）" onClick={() => view?.topView()}>
                俯视
              </ViewButton>
              {terrain.decor.length > 0 && (
                <ViewButton
                  icon={greenery ? "tree" : "bare"}
                  title="岛上的草木是示意的，挡住视线时可以隐藏"
                  aria-pressed={greenery}
                  onClick={() => setGreenery(!greenery)}
                >
                  草木
                </ViewButton>
              )}
              <ViewChoice
                icon="quality"
                label="画质"
                title="画质。自动：按这台电脑画得快慢自己调，卡了降一档，顺了再升回去。也可以固定在某一档。"
                shown={`画质${QUALITY_LABEL[quality === "auto" ? (tier ?? "auto") : quality]}`}
                value={quality}
                options={QUALITY_CHOICES.map((choice) => [
                  choice,
                  choice === "auto" && quality === "auto" && tier
                    ? `自动 · ${QUALITY_LABEL[tier]}`
                    : QUALITY_LABEL[choice],
                ])}
                onChoose={(value) => {
                  const choice = isQualityChoice(value) ? value : "auto";
                  setQuality(choice);
                  rememberQuality(choice);
                }}
              />
              <ViewChoice
                icon="pace"
                label="镜头速度"
                title="镜头速度。按键平移、转动、飞行，鼠标转动，滚轮缩放和升降都跟着变快或变慢。"
                shown={`镜头${PACES.find(([known]) => known === pace)![1]}`}
                value={pace}
                options={PACES.map(([known, label]) => [known, label])}
                onChoose={(value) => {
                  const known = isPace(value) ? value : "normal";
                  setPace(known);
                  rememberPace(known);
                }}
              />
              {extras}
            </div>
            {building && <LayerStaff session={session} />}
          </div>
        </div>

        <div className="pl-dock" data-edge="bottom" data-away={away}>
          <Message session={session} />
          <div className="pl-bench">
            {building && <Hand session={session} />}
            <History session={session} always={building} />
          </div>
          {building && <Hotbar session={session} icons={icons} view={view} />}
        </div>

        {pack && report && (
          <PackReport pack={pack} session={session} onClose={() => setReport(false)} />
        )}
        {host && <Files session={session} host={host} onPack={setSource} />}
        {placing && <Placing session={session} host={placing} onFocusView={focusView} />}
      </div>
    </div>
  );
}
