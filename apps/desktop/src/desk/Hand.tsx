import { Icon } from "@pokoloom/island-editor/paper";
import { describeConnection, describeStop, describeStopButton, usePress } from "@pokoloom/virtual-gamepad";
import type { GamepadSession, SessionView } from "@pokoloom/virtual-gamepad";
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
  const simulated = view.controller.device?.simulated ?? false;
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
        // 不用悬停提示：它会弹在旁边的急停上。
        aria-description={
          open
            ? "关闭虚拟手柄（Esc）"
            : ready
              ? `打开虚拟手柄，${simulated ? "按键不会发到任何主机" : "用键盘操作主机"}`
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
  const { disabled, busy } = describeStopButton(view);
  const stop = () => void gamepad.emergencyStop();
  const press = usePress(!disabled, stop);
  const holding = useHeldEscape(!disabled, stop);
  return (
    <button
      {...press}
      type="button"
      className="pl-app-estop"
      disabled={disabled}
      aria-busy={busy}
      data-holding={holding || stopping || undefined}
      title={disabled ? "连接输入设备后才能使用" : "松开全部按键，停用设备。按住 Esc 一秒也行"}
    >
      <svg viewBox="0 0 76 76" aria-hidden="true">
        <path className="pl-app-estop-focus" d="M20.2 -5H55.8L81 20.2V55.8L55.8 81H20.2L-5 55.8V20.2Z" />
        <path className="pl-app-estop-rim" d="M22.3 0H53.7L76 22.3V53.7L53.7 76H22.3L0 53.7V22.3Z" />
        <path className="pl-app-estop-face" d="M24.4 5H51.6L71 24.4V51.6L51.6 71H24.4L5 51.6V24.4Z" />
        <path className="pl-app-estop-hold" pathLength={100} d="M38 7.5H50.6L68.5 25.4V50.6L50.6 68.5H25.4L7.5 50.6V25.4L25.4 7.5Z" />
      </svg>
      <strong>急停</strong>
      {stopWords(view).map((word) => (
        <span key={word}>{word}</span>
      ))}
    </button>
  );
}

/** 「急停」下面写什么。没有固件的回报，就不说已经停了。 */
function stopWords(view: SessionView): string[] {
  const { disabled, busy, label } = describeStopButton(view);
  if (disabled || busy) return [label];
  if (describeConnection(view).state !== "stopped") return ["按住 Esc", "一秒"];
  const result = describeStop(view)?.result;
  // `none` 是设备还没有打开，什么都没有发出去。
  return [result === "firmwareProcessed" || result === "none" ? "已停" : "没确认", "可再按"];
}

/** 输入法正在用键盘时，按键的名字是 Process，只能看位置。 */
const isEscape = ({ key, code }: KeyboardEvent) => key === "Escape" || (key === "Process" && code === "Escape");

/** 在本窗口里按住 Esc 满一秒。提前松开、切走窗口都重新算。 */
function useHeldEscape(enabled: boolean, onHeld: () => void): boolean {
  const [holding, setHolding] = useState(false);
  const act = useRef(onHeld);
  act.current = onHeld;
  /** 这一次按住已经停过了，不再停。 */
  const spent = useRef(false);
  /** 上一次看见 Esc 按着的时刻。 */
  const seen = useRef(0);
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
      spent.current = true;
      act.current();
    };
    const down = (event: KeyboardEvent) => {
      if (!isEscape(event)) return;
      // 在别的窗口里或断线时松开，这里收不到。按住时系统会不停地重复，隔了一阵才又看见，就是松开过。
      if (!event.repeat || event.timeStamp - seen.current > 2 * HOLD_MS) spent.current = false;
      seen.current = event.timeStamp;
      if (timer !== undefined || event.ctrlKey || event.altKey || event.metaKey) return;
      // 第一下可能没传到页面，比如先收起了下拉列表，所以从看见的那一下算起，不管是不是重复的。
      if (spent.current) return;
      since = event.timeStamp;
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
      if (!isEscape(event)) return;
      end(event);
      spent.current = false;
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
