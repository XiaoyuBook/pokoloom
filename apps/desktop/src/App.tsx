import { EditorSession, readCatalog } from "@pokoloom/island-editor/core";
import type { GamepadSession } from "@pokoloom/virtual-gamepad";
import { useCallback, useEffect, useState, useSyncExternalStore } from "react";
import type { ReactNode, SyntheticEvent } from "react";
import type { CaptureController, DeviceController, PadController } from "./api";
import { UnsavedDialog } from "./components/UnsavedDialog";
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
  const [saveProblem, setSaveProblem] = useState<Notice>();
  const swap = useCallback(() => setLead(other), []);
  const toggle = (id: PaperId) => setPaper((open) => (open === id ? null : id));

  const view = useSyncExternalStore(gamepad.subscribe, gamepad.getView);
  const { open: padOpen, grab } = useSyncExternalStore(pad.subscribe, pad.getState);
  const [mode, setMode] = useControlMode(gamepad, view);

  // 没有目录时也先铺开一座示意小岛，只能看，不能摆。
  const [sketch] = useState(() => EditorSession.island(readCatalog(NO_CATALOG)));
  const session = files.session ?? (files.restoring || files.busy === "start" ? null : sketch);
  const { catalog, blueprint } = files.workspace;
  const terrain = useSyncExternalStore(session?.subscribe ?? never, () => session?.state.plan.terrain.name);
  const saved = blueprint?.fileName.replace(/\.json$/i, "");
  // 不能在岛上编辑的蓝图，岛上铺着的不是它，海面上就不能印它的名字。
  const title = (files.session && saved) || (terrain ? "我的岛" : "空白平台");
  const building = useSyncExternalStore(session?.subscribe ?? never, () => (session?.state.plot ?? null) !== null);
  const narrow = useMedia("(max-width: 899px), (max-height: 619px)");

  const save = async () => {
    const problem = await files.save();
    setSaveProblem(problem);
    if (problem && problem.type !== "cancelled") setPaper("plan");
  };
  useProblems(files, setPaper);

  // 键盘正归主机时，字打不进来。输入框本来就有焦点时，再单击它不会触发 focus，所以按下鼠标也算。
  const pauseToType = ({ target }: SyntheticEvent) => {
    if (isTextField(target)) pad.typing();
  };
  // 单击画面就开始操作，与单击浮窗相同。
  const wanted = mode === "pointer" ? "all" : "keys";
  const click =
    padOpen && view.ready && grab !== wanted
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
        saveProblem={saveProblem}
        onSave={() => void save()}
        onOpen={setPaper}
        onClose={close}
      />
    ),
    picture: <PictureLetter capture={capture} onClose={close} />,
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
  // 平面图开着时蓝图换没了，那张信纸就不在了。
  const letter = paper && papers[paper];
  const open = letter ? paper : null;
  const asking = files.question !== null;
  useShortcuts({ asking, reading: open !== null, padOpen, onSwap: swap, onClosePad: () => pad.close() });
  return (
    <div
      className="pl-app pl-paper"
      data-lead={lead}
      data-letter={open ?? undefined}
      onFocusCapture={pauseToType}
      onPointerDownCapture={pauseToType}
    >
      <Hand gamepad={gamepad} pad={pad} asking={asking} onConnect={() => setPaper("device")} />
      <div className="pl-app-desktop" inert={asking}>
        <Stage lead={lead} onSwap={swap}>
          <Island
            files={files}
            session={session}
            title={title}
            theme={theme}
            emptyItems={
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
            }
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
          open={open}
          onOpen={toggle}
          onSave={() => void save()}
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
function useProblems({ notices, restoreFailed, blocked }: WorkspaceState, open: (paper: PaperId) => void): void {
  const { catalog, blueprint, pack } = notices;
  const show = (notice: Notice | null | undefined) => {
    if (notice && notice.type !== "cancelled") open("plan");
  };
  useEffect(() => show(catalog), [catalog]);
  useEffect(() => show(blueprint), [blueprint]);
  useEffect(() => show(pack), [pack]);
  useEffect(() => show(restoreFailed), [restoreFailed]);
  useEffect(() => {
    if (blocked !== null) open("plan");
  }, [blocked, open]);
}

interface Shortcuts {
  asking: boolean;
  /** 开着信纸。 */
  reading: boolean;
  padOpen: boolean;
  onSwap: () => void;
  onClosePad: () => void;
}
/** F 互换。浮窗开着、键盘又在电脑这边时，Esc 关掉浮窗；先轮到打开的信纸。 */
function useShortcuts({ asking, reading, padOpen, onSwap, onClosePad }: Shortcuts): void {
  useEffect(() => {
    const plain = (event: KeyboardEvent) =>
      !asking && !event.repeat && !event.defaultPrevented && !event.ctrlKey && !event.altKey && !event.metaKey;
    // 等到最后才轮到互换：正在录新键位时，按 F 是在选键。
    const onSwapKey = (event: KeyboardEvent) => {
      if (!plain(event) || event.key.toLowerCase() !== "f" || isTextField(event.target)) return;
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
    addEventListener("keydown", onSwapKey);
    addEventListener("keydown", onEscape, true);
    return () => {
      removeEventListener("keydown", onSwapKey);
      removeEventListener("keydown", onEscape, true);
    };
  }, [asking, reading, padOpen, onSwap, onClosePad]);
}
