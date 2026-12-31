import { EditorSession, readCatalog } from "@pokoloom/island-editor/core";
import type { GamepadSession } from "@pokoloom/virtual-gamepad";
import { useCallback, useEffect, useMemo, useState, useSyncExternalStore } from "react";
import type { ReactNode, SyntheticEvent } from "react";
import type { CaptureController, DeviceController, PadController } from "./api";
import { UnsavedDialog } from "./components/UnsavedDialog";
import { describeCapture } from "./components/capture";
import { isTextField } from "./contextMenu";
import { Desk } from "./desk/Desk";
import { Hand } from "./desk/Hand";
import { Slips } from "./desk/Slips";
import type { PaperId } from "./desk/papers";
import { CatalogSheet } from "./letters/CatalogSheet";
import { DeviceLetter } from "./letters/DeviceLetter";
import { DrawingSheet } from "./letters/DrawingSheet";
import { KeysSheet } from "./letters/KeysSheet";
import { PictureLetter } from "./letters/PictureLetter";
import { PlanLetter } from "./letters/PlanLetter";
import { Foot } from "./stage/Foot";
import { Game } from "./stage/Game";
import { Island } from "./stage/Island";
import { Stage } from "./stage/Stage";
import { other } from "./stage/layout";
import type { Lead } from "./stage/layout";
import { useMedia, useTheme } from "./theme";
import { useControlMode } from "./useControlMode";
import { useWorkspace } from "./useWorkspace";
import type { Notice, WorkspaceState } from "./useWorkspace";

interface Props {
  gamepad: GamepadSession;
  /** 选择设备用。测试里只给会话时不能选择。 */
  devices?: DeviceController | undefined;
  pad: PadController;
  capture: CaptureController;
}

/** 打开软件，面前就是岛。岛和游戏画面随时互换，左下角连接，右下角是手柄和急停。 */
export function App({ gamepad, devices, pad, capture }: Props) {
  const files = useWorkspace();
  const theme = useTheme();
  const [lead, setLead] = useState<Lead>("island");
  const [paper, setPaper] = useState<PaperId | null>(null);
  const swap = useCallback(() => setLead(other), []);
  const toggle = (id: PaperId) => setPaper((open) => (open === id ? null : id));

  const view = useSyncExternalStore(gamepad.subscribe, gamepad.getView);
  const { open: padOpen, grab } = useSyncExternalStore(pad.subscribe, pad.getState);
  const [mode, setMode] = useControlMode(gamepad, view);

  // 没有目录时也先铺开现在用的岛，没有就铺示意小岛。只能看，不能摆。
  const land = files.island?.land ?? null;
  const sketch = useMemo(() => {
    const none = readCatalog(NO_CATALOG);
    return land ? EditorSession.field(none, land) : EditorSession.island(none);
  }, [land]);
  const session = files.session ?? (files.restoring || files.busy === "start" ? null : sketch);
  const { catalog, blueprint } = files.workspace;
  const terrain = useSyncExternalStore(session?.subscribe ?? never, () => session?.state.plan.terrain.name);
  const saved = blueprint?.fileName.replace(/\.json$/i, "");
  // 不能在岛上编辑的蓝图，岛上铺着的不是它，海面上就不能印它的名字。
  const title = (files.session && saved) || (terrain ? "我的岛" : "空白平台");
  const building = useSyncExternalStore(session?.subscribe ?? never, () => (session?.state.plot ?? null) !== null);
  const narrow = useMedia("(max-width: 899px), (max-height: 619px)");
  useProblems(files, setPaper);

  // 键盘正归主机时，字打不进来。输入框本来就有焦点时，再单击它不会触发 focus，所以按下鼠标也算。
  const pauseToType = ({ target }: SyntheticEvent) => {
    if (isTextField(target)) pad.typing();
  };
  // 单击画面就开始操作，与单击浮窗相同。看不到主机此刻在做什么时，不能一点就把键盘交出去。
  const picture = useSyncExternalStore(capture.subscribe, capture.getState);
  const watching = describeCapture(picture).state === "connected";
  // 键盘归主机时，按键是在操作主机。钩子只拦下有键位、设备也有的键，其余的照样送到这里，
  // 所以 F 和岛的快捷键这时都不能响应。
  const shortcut = !padOpen || grab === "paused";
  const wanted = mode === "pointer" ? "all" : "keys";
  const click =
    watching && padOpen && view.ready && grab !== wanted
      ? {
          hint: mode === "pointer" ? "单击画面，把鼠标交给主机。" : "单击画面继续操作。",
          run: () => pad.enter(wanted),
        }
      : null;

  const close = () => setPaper(null);
  const papers: Record<PaperId, ReactNode> = {
    plan: (
      <PlanLetter
        files={files}
        title={saved ?? title}
        onOpen={setPaper}
        onClose={close}
      />
    ),
    picture: <PictureLetter capture={capture} shortcut={shortcut} onClose={close} />,
    device: (
      <DeviceLetter
        session={gamepad}
        devices={devices}
        pad={pad}
        mode={mode}
        onMode={setMode}
        onKeys={() => setPaper("keys")}
        onClose={close}
      />
    ),
    drawing: blueprint && <DrawingSheet files={files} plan={blueprint} catalog={catalog} onClose={close} />,
    catalog: catalog && <CatalogSheet files={files} catalog={catalog} onClose={close} />,
    keys: <KeysSheet session={gamepad} pad={pad} mode={mode} onClose={close} />,
  };
  // 平面图铺开着时蓝图没了，信纸也就没了。不忘掉的话，再打开别的蓝图，它会自己又铺开。
  const letter = paper && papers[paper];
  if (paper && !letter) setPaper(null);
  const asking = files.question !== null;
  useShortcuts({ asking, reading: paper !== null, padOpen, shortcut, onSwap: swap, onClosePad: () => pad.close() });
  return (
    <div
      className="pl-app pl-paper"
      data-lead={lead}
      data-letter={paper ?? undefined}
      onFocusCapture={pauseToType}
      onPointerDownCapture={pauseToType}
    >
      <Hand gamepad={gamepad} pad={pad} asking={asking} onConnect={() => setPaper("device")} />
      <div className="pl-app-desktop" inert={asking}>
        <Stage lead={lead} shortcut={shortcut} onSwap={swap}>
          <Island
            files={files}
            session={session}
            title={title}
            theme={theme}
            shortcuts={shortcut}
            emptyItems={files.blocked ? (
              <>
                <p>{`打开的${blueprint ? "蓝图不能在岛上编辑" : "素材目录不能用来规划"}。这里铺的${land ? "只是地形" : "是一座示意小岛"}，没有物件可摆。`}</p>
                <button type="button" className="pl-button pl-primary" onClick={() => setPaper("plan")}>
                  看原因和办法
                </button>
              </>
            ) : (
              <>
                <p>有了素材目录，才知道有哪些物件、各占几格。</p>
                <button
                  type="button"
                  className="pl-button pl-primary"
                  disabled={!files.available || files.busy !== null}
                  onClick={() => void files.open("catalog")}
                >
                  打开素材目录
                </button>
              </>
            )}
          />
          <Game capture={capture} click={click} onConnect={() => setPaper("picture")} />
          <Foot gamepad={gamepad} pad={pad} capture={capture} mode={mode} hint={click?.hint} />
        </Stage>
        {letter}
        <Desk
          files={files}
          session={session}
          title={saved ?? title}
          gamepad={gamepad}
          devices={devices}
          capture={capture}
          open={paper}
          onOpen={toggle}
          small={lead === "game" || building || narrow}
        />
      </div>
      <Slips gamepad={gamepad} devices={devices} syncUncertain={files.syncUncertain} />
      {files.question && <UnsavedDialog question={files.question} />}
    </div>
  );
}

const never = () => () => {};
const NO_CATALOG = {
  schema_version: "1.0.0",
  catalog_id: "none",
  catalog_version: "0",
  coordinate_system: { rotation_axis: "y_cw" },
  placeables: [],
};

/** 打开、恢复没有成功，或蓝图不能编辑时，翻出写着原因和办法的那张信纸。 */
function useProblems({ notices, island, restoreFailed, blocked, workspace }: WorkspaceState, open: (paper: PaperId) => void): void {
  const { catalog, blueprint, save, new: created, pack } = notices;
  const show = (notice: Notice | null | undefined) => {
    if (notice && notice.type !== "cancelled") open("plan");
  };
  useEffect(() => show(catalog), [catalog]);
  useEffect(() => show(blueprint), [blueprint]);
  useEffect(() => show(save), [save]);
  useEffect(() => show(created), [created]);
  useEffect(() => show(pack), [pack]);
  useEffect(() => show(notices.island), [notices.island]);
  useEffect(() => show(island?.problem), [island?.problem]);
  useEffect(() => show(restoreFailed), [restoreFailed]);
  // 接连两份不能编辑的原因可能一样，所以蓝图换了也要看。
  useEffect(() => {
    if (blocked !== null) open("plan");
  }, [blocked, workspace.blueprint, open]);
}

interface Shortcuts {
  asking: boolean;
  /** 开着信纸。 */
  reading: boolean;
  padOpen: boolean;
  /** 键盘在电脑这边。 */
  shortcut: boolean;
  onSwap: () => void;
  onClosePad: () => void;
}
/**
 * 键盘在电脑这边时 F 互换；在主机那边时，漏过来的键一律不起作用。
 * 浮窗开着、键盘又在电脑这边时，Esc 关掉浮窗；先轮到打开的信纸。
 */
function useShortcuts({ asking, reading, padOpen, shortcut, onSwap, onClosePad }: Shortcuts): void {
  useEffect(() => {
    const plain = (event: KeyboardEvent) =>
      !asking && !event.repeat && !event.defaultPrevented && !event.ctrlKey && !event.altKey && !event.metaKey;
    // 等到最后才轮到互换：正在录新键位时，按 F 是在选键。
    const onSwapKey = (event: KeyboardEvent) => {
      if (!shortcut || !plain(event) || event.key.toLowerCase() !== "f" || isTextField(event.target)) return;
      event.preventDefault();
      onSwap();
    };
    // 赶在编辑器前面：关掉浮窗的那一下，不能顺带退出地块。
    const onEscape = (event: KeyboardEvent) => {
      if (!plain(event) || event.key !== "Escape" || !padOpen || reading) return;
      event.preventDefault();
      event.stopPropagation();
      onClosePad();
    };
    // 键盘归主机时漏过来的键不是按给这个窗口的：不能按动拿着焦点的按钮，也到不了任何控件。
    // 急停永远够得着：Tab 照常挪焦点，焦点在急停上时什么都不拦；Esc 是急停和出口，也不拦。
    // 带 Ctrl、Alt、Win 的是留给电脑的系统快捷键，照常放行。
    // 松开只取消默认动作、仍然传下去：按住移动镜头时键盘归了主机，松手还得让镜头停下来。
    const onLeak = (event: KeyboardEvent) => {
      if (shortcut || event.ctrlKey || event.altKey || event.metaKey) return;
      if (event.key === "Escape" || event.key === "Tab") return;
      if (event.target instanceof Element && event.target.closest(".pl-app-estop")) return;
      event.preventDefault();
      if (event.type === "keydown") event.stopPropagation();
    };
    addEventListener("keydown", onLeak, true);
    addEventListener("keyup", onLeak, true);
    addEventListener("keydown", onSwapKey);
    addEventListener("keydown", onEscape, true);
    return () => {
      removeEventListener("keydown", onLeak, true);
      removeEventListener("keyup", onLeak, true);
      removeEventListener("keydown", onSwapKey);
      removeEventListener("keydown", onEscape, true);
    };
  }, [asking, reading, padOpen, shortcut, onSwap, onClosePad]);
}
