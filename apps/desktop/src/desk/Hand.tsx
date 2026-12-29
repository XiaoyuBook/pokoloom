import { Icon } from "@pokoloom/island-editor/paper";
import { describeConnection, describeStopButton } from "@pokoloom/virtual-gamepad";
import type { GamepadSession } from "@pokoloom/virtual-gamepad";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { PadController } from "../api";
import { issueMessage } from "../messages";

interface Props {
  gamepad: GamepadSession;
  pad: PadController;
  /** 正在询问没保存的改动。手柄先不能点，急停不受影响。 */
  asking: boolean;
  /** 还没连上设备时，先去连接。 */
  onConnect: () => void;
}

/** 右下角：手柄和急停。永远在最上层，什么都不会盖住它。 */
export function Hand({ gamepad, pad, asking, onConnect }: Props) {
  return (
    <div className="pl-app-hand">
      {/* 急停排在前面，按一下 Tab 就到。样式再把它放回最右边。 */}
      <EmergencyStop gamepad={gamepad} pad={pad} />
      <div className="pl-app-hand-pad" inert={asking}>
        <PadButton gamepad={gamepad} pad={pad} onConnect={onConnect} />
      </div>
    </div>
  );
}

/** 就一个按钮：点一下弹出浮窗，键盘归主机；再点一下，或按 Esc，关掉。 */
function PadButton({ gamepad, pad, onConnect }: Omit<Props, "asking">) {
  const view = useSyncExternalStore(gamepad.subscribe, gamepad.getView);
  const { available, open, opening, problem } = useSyncExternalStore(pad.subscribe, pad.getState);
  const { state } = describeConnection(view);
  const [read, setRead] = useState(false);
  useEffect(() => {
    if (opening) setRead(false);
  }, [opening]);

  const ready = available && state === "connected";
  const toggle = () => {
    if (open) pad.close();
    else if (ready) void pad.open();
    else onConnect();
  };
  const issue = problem !== null && !read ? issueMessage(problem) : null;
  return (
    <>
      {issue && (
        <div className="pl-app-hand-slip" role="alert">
          <strong>{issue.title}</strong>
          <p>{issue.fix}</p>
          <button type="button" className="pl-link" onClick={() => setRead(true)}>
            知道了
          </button>
        </div>
      )}
      <button
        type="button"
        className={open || ready ? "pl-app-pad pl-stamp" : "pl-app-pad pl-blank"}
        aria-pressed={open}
        disabled={opening}
        title={
          open
            ? "关闭虚拟手柄（Esc）"
            : ready
              ? "打开虚拟手柄，用键盘操作主机"
              : available
                ? "连上设备后，点一下就能操作主机"
                : "浏览器里不能打开，需要桌面软件"
        }
        onClick={toggle}
      >
        <span className={open || ready ? "pl-face" : undefined} data-tone={open ? "blue" : "mint"}>
          <Icon name="pad" size={34} />
          {opening ? "正在打开" : open ? "Esc 关闭" : "手柄"}
        </span>
      </button>
    </>
  );
}

const HOLD_MS = 1000;

/** 从设备的真实状态得出能不能按。浮窗接管键盘时，按住 Esc 由 Rust 端负责；其余时候由这里负责。 */
function EmergencyStop({ gamepad, pad }: { gamepad: GamepadSession; pad: PadController }) {
  const view = useSyncExternalStore(gamepad.subscribe, gamepad.getView);
  const { stopping } = useSyncExternalStore(pad.subscribe, pad.getState);
  const { disabled, busy, label } = describeStopButton(view);
  const stop = () => void gamepad.emergencyStop();
  const holding = useHeldEscape(!disabled, stop);
  const words = disabled || busy ? [label] : describeConnection(view).state === "stopped" ? ["已停", "可再按"] : ["按住 Esc", "一秒"];
  return (
    <button
      type="button"
      className="pl-app-estop"
      disabled={disabled}
      aria-busy={busy}
      data-holding={holding || stopping || undefined}
      title={disabled ? "连接输入设备后才能使用" : "松开全部按键，停用设备。按住 Esc 一秒也行"}
      // 按下去就停，不等松开，手滑到外面也算。停用的按钮也收得到「按下」。
      onPointerDown={({ button }) => {
        if (button === 0 && !disabled) stop();
      }}
      // 键盘和读屏软件触发的点击没有「按下」这一步，次数是 0。鼠标的那一次已经停过了。
      onClick={({ detail }) => {
        if (detail === 0) stop();
      }}
    >
      <svg viewBox="0 0 76 76" aria-hidden="true">
        <path className="pl-app-estop-focus" d="M20.2 -5H55.8L81 20.2V55.8L55.8 81H20.2L-5 55.8V20.2Z" />
        <path className="pl-app-estop-rim" d="M22.3 0H53.7L76 22.3V53.7L53.7 76H22.3L0 53.7V22.3Z" />
        <path className="pl-app-estop-face" d="M24.4 5H51.6L71 24.4V51.6L51.6 71H24.4L5 51.6V24.4Z" />
        <path className="pl-app-estop-hold" pathLength={100} d="M38 7.5H50.6L68.5 25.4V50.6L50.6 68.5H25.4L7.5 50.6V25.4L25.4 7.5Z" />
      </svg>
      <strong>急停</strong>
      {words.map((word) => (
        <span key={word}>{word}</span>
      ))}
    </button>
  );
}

/** 在本窗口里按住 Esc 满一秒。提前松开、切走窗口都重新算。 */
function useHeldEscape(enabled: boolean, onHeld: () => void): boolean {
  const [holding, setHolding] = useState(false);
  const act = useRef(onHeld);
  act.current = onHeld;
  useEffect(() => {
    if (!enabled) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let since = 0;
    const cancel = () => {
      clearTimeout(timer);
      timer = undefined;
      setHolding(false);
    };
    const finish = () => {
      cancel();
      act.current();
    };
    const down = ({ key, repeat, ctrlKey, altKey, metaKey, timeStamp }: KeyboardEvent) => {
      if (key !== "Escape" || repeat || timer !== undefined || ctrlKey || altKey || metaKey) return;
      since = timeStamp;
      setHolding(true);
      timer = setTimeout(finish, HOLD_MS);
    };
    // 界面卡住时，松开可能比定时器先轮到。以事件自己的时刻为准，确实按满一秒就要急停。
    const end = ({ timeStamp }: Event) => {
      if (timer === undefined) return;
      if (timeStamp - since >= HOLD_MS) finish();
      else cancel();
    };
    const up = (event: KeyboardEvent) => {
      if (event.key === "Escape") end(event);
    };
    addEventListener("keydown", down, true);
    addEventListener("keyup", up, true);
    addEventListener("blur", end);
    return () => {
      cancel();
      removeEventListener("keydown", down, true);
      removeEventListener("keyup", up, true);
      removeEventListener("blur", end);
    };
  }, [enabled]);
  return holding;
}
