import { useEffect, useRef, useState, useSyncExternalStore, type PointerEvent, type ReactNode } from "react";
import { MAX_LOCK_MS, type ControlMode } from "./client.ts";
import { ControllerHalf, pointerRelease } from "./ControllerHalf.tsx";
import { describeConnection, describeStop, describeStopButton } from "./labels.ts";
import type { GamepadSession, SessionNotice, SessionView } from "./session.ts";
import { SettingsPanel } from "./SettingsPanel.tsx";
import {
  DEFAULT_SETTINGS,
  actionLabel,
  findAction,
  parseStickAction,
  type GamepadSettings,
} from "./settings.ts";

export interface VirtualGamepadProps {
  /** 由宿主在应用级别创建并长期持有，切换页面时不要销毁。 */
  readonly session: GamepadSession;
  /** 不传时由组件自己保存，卸载后恢复默认。 */
  readonly settings?: GamepadSettings;
  readonly onSettingsChange?: (settings: GamepadSettings) => void;
  /** 宿主已常驻显示接到同一会话的急停按钮和结果时设为 true，本组件不再重复显示。 */
  readonly hostStop?: boolean;
  /** 显示在两侧手柄之间的主机画面。 */
  readonly screen?: ReactNode;
  /** 此刻有没有画面可以拖动。为 true 时，鼠标模式下在画面上拖动等同于位移区，否则仍显示位移区。 */
  readonly screenDraggable?: boolean;
  /** 有画面时，让画面还是手柄占更大的地方。默认手柄。 */
  readonly emphasis?: "screen" | "gamepad";
}

export function VirtualGamepad({
  session,
  settings,
  onSettingsChange,
  hostStop = false,
  screen,
  screenDraggable = false,
  emphasis = "gamepad",
}: VirtualGamepadProps) {
  const view = useSyncExternalStore(session.subscribe, session.getView);
  const [ownSettings, setOwnSettings] = useState(DEFAULT_SETTINGS);
  const [editing, setEditing] = useState(false);
  const current = settings ?? ownSettings;
  const draggable = Boolean(screen) && screenDraggable;

  useReleaseOnLeave(session);
  useKeyboard(session, current, !editing);
  useEffect(() => session.setLockDuration(current.lockDurationMs), [session, current.lockDurationMs]);

  const changeSettings = (next: GamepadSettings) => {
    setOwnSettings(next);
    onSettingsChange?.(next);
  };
  const toggleEditing = () => {
    session.releaseMomentary();
    setEditing(!editing);
  };

  return (
    <div className="pl-gamepad">
      <Header session={session} view={view} hostStop={hostStop} />
      {!hostStop && <StopBanner view={view} />}
      <Notice view={view} />
      {editing ? (
        <SettingsPanel settings={current} onChange={changeSettings} onClose={toggleEditing} />
      ) : (
        <div className="pl-sheet" data-screen={screen ? emphasis : undefined}>
          <ControllerHalf
            side="left"
            session={session}
            view={view}
            bindings={current.keyboardEnabled ? current.bindings : null}
          />
          <div className="pl-center">
            {screen && (
              <Screen session={session} view={view} gain={current.pointerGain} draggable={draggable}>
                {screen}
              </Screen>
            )}
            <Console session={session} view={view} settings={current} onEdit={toggleEditing} hasPad={!draggable} />
          </div>
          <ControllerHalf
            side="right"
            session={session}
            view={view}
            bindings={current.keyboardEnabled ? current.bindings : null}
          />
        </div>
      )}
    </div>
  );
}

/** 离开界面时松开未锁定的按键，不断开设备。 */
function useReleaseOnLeave(session: GamepadSession): void {
  useEffect(() => {
    const release = () => session.releaseMomentary();
    const onVisibility = () => {
      if (document.hidden) release();
    };
    window.addEventListener("blur", release);
    window.addEventListener("pagehide", release);
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      window.removeEventListener("blur", release);
      window.removeEventListener("pagehide", release);
      document.removeEventListener("visibilitychange", onVisibility);
      release();
    };
  }, [session]);
}

function isTyping(target: EventTarget | null): boolean {
  return (
    target instanceof HTMLElement &&
    (target.isContentEditable ||
      target.closest("input, textarea, select, [contenteditable], [role=textbox]") !== null)
  );
}

function useKeyboard(session: GamepadSession, settings: GamepadSettings, active: boolean): void {
  const { bindings, keyboardEnabled } = settings;
  const enabled = active && keyboardEnabled;
  useEffect(() => {
    if (!enabled) return;
    const held = new Set<string>();
    const onKeyDown = (event: KeyboardEvent) => {
      if (isTyping(event.target) || event.ctrlKey || event.altKey || event.metaKey) return;
      if (event.code === "Escape") {
        session.releaseAll();
        return;
      }
      const action = findAction(bindings, event.code);
      if (!action || !session.getView().ready) return;
      // 方向键等会滚动页面。
      event.preventDefault();
      // 统一松开之后，仍按着的键靠自动重复不能再次按下。
      if (event.repeat) return;
      const source = `key:${event.code}`;
      held.add(source);
      const stick = parseStickAction(action);
      if (stick) session.pressStick(source, stick.side, stick.direction);
      else session.press(source, action as Exclude<typeof action, `${string}Stick.${string}`>);
    };
    const onKeyUp = (event: KeyboardEvent) => {
      const source = `key:${event.code}`;
      if (held.delete(source)) session.release(source);
    };
    // 切到输入框后，对应的松开事件可能收不到。
    const onFocusIn = (event: FocusEvent) => {
      if (isTyping(event.target)) releaseHeld();
    };
    const releaseHeld = () => {
      for (const source of held) session.release(source);
      held.clear();
    };
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp, true);
    document.addEventListener("focusin", onFocusIn);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp, true);
      document.removeEventListener("focusin", onFocusIn);
      releaseHeld();
    };
  }, [session, bindings, enabled]);
}

const MODE_LABELS: Record<ControlMode, string> = { gamepad: "手柄", pointer: "鼠标" };

function Header({ session, view, hostStop }: { session: GamepadSession; view: SessionView; hostStop: boolean }) {
  const { connection, device, mode, error } = view.controller;
  const [wantedMode, setWantedMode] = useState<ControlMode>(mode);
  const modes = device?.capabilities.modes ?? [];
  const live = connection === "connected" || connection === "connecting";
  const stopping = view.stop?.phase === "pending";
  const link = describeConnection(view);
  const halted = link.state === "stopped";
  const stopButton = describeStopButton(view);
  const selected = live ? mode : modes.includes(wantedMode) ? wantedMode : (modes[0] ?? "gamepad");

  return (
    <header className="pl-header" data-host-stop={hostStop ? "" : undefined}>
      <div className="pl-device">
        <strong>{device ? device.name : "没有选择设备"}</strong>
        <span className="pl-muted">{device ? device.detail : !error && "请先选择设备"}</span>
        {device?.simulated && <span className="pl-tag">模拟设备</span>}
      </div>
      <div className="pl-link" role="status" data-connection={link.state}>
        <i aria-hidden="true" />
        {link.label}
      </div>
      <div className="pl-modes" role="group" aria-label="操作模式">
        {(["gamepad", "pointer"] as const).map((value) => (
          <button
            key={value}
            type="button"
            aria-pressed={selected === value}
            disabled={
              !modes.includes(value) ||
              connection === "connecting" ||
              stopping ||
              (connection === "connected" && !halted && !view.ready)
            }
            title={
              device && !modes.includes(value)
                ? device.capabilities.unsupportedReason
                : connection === "connected" ? "切换模式前会先尝试松开全部按键" : undefined
            }
            onClick={() => {
              setWantedMode(value);
              if (connection === "connected" && !halted) void session.setMode(value);
            }}
          >
            {MODE_LABELS[value]}
          </button>
        ))}
      </div>
      {live && !halted ? (
        <button type="button" className="pl-button" onClick={() => void session.disconnect()}>
          {connection === "connecting" ? "取消" : "断开"}
        </button>
      ) : (
        <button
          type="button"
          className="pl-button pl-button-primary"
          disabled={!device || stopping}
          onClick={() => void session.connect(selected)}
        >
          {halted ? "重新连接" : "连接"}
        </button>
      )}
      {!hostStop && (
        <button
          type="button"
          className="pl-stop"
          disabled={stopButton.disabled}
          aria-busy={stopButton.busy}
          onClick={() => void session.emergencyStop()}
        >
          <strong>急停</strong>
          <small>{stopButton.label}</small>
        </button>
      )}
    </header>
  );
}

function StopBanner({ view }: { view: SessionView }) {
  const report = describeStop(view);
  return (
    <div className="pl-stop-live" role="alert">
      {report && (
        <p className="pl-banner" data-result={report.result}>
          <strong>{report.title}</strong>
          <span>{report.next}</span>
        </p>
      )}
    </div>
  );
}

const NOTICE_TEXT: Record<SessionNotice, string> = {
  submitFailed: "刚才的输入没有得到确认，已清除本地输入和锁定。",
  oppositeDirections: "这个设备不能同时按住相反的方向，已清除本地输入和锁定。",
  busy: "刚才设备由自动施工占用，手动按键没有生效。",
  detached: "控制权已转到重新载入的界面，这里的按键不再生效。",
  lockLost: "锁定没有在设备上生效，或未继续生效，请看准后重新锁定。",
  commandFailed: "操作没有完成，请再试一次。",
};

function Notice({ view }: { view: SessionView }) {
  const { controller, notice, releasePending } = view;
  const waiting = controller.operating
    ? "设备正在处理上一项操作，已清除本地输入并正在尝试松键，完成前不接受新按键。"
    : null;
  const occupied = controller.occupied
    ? "自动施工正在使用设备，手动按键不会生效。急停仍可使用。"
    : null;
  const text =
    controller.error ??
    occupied ??
    waiting ??
    (releasePending && notice === "submitFailed"
      ? "刚才的输入没有得到确认。"
      : releasePending && notice === "oppositeDirections"
        ? "这个设备不能同时按住相反的方向。"
        : notice && NOTICE_TEXT[notice]);
  const pending = !controller.error && !occupied && !waiting && releasePending;
  return (
    <div role="status">
      {(text || pending) && (
        <p className="pl-notice">
          {text}
          {pending && " 已清除本地输入，正在等待设备确认（仅指控制端接收中立快照）。确认前不接受新按键。"}
        </p>
      )}
    </div>
  );
}

interface ConsoleProps {
  readonly session: GamepadSession;
  readonly view: SessionView;
  readonly settings: GamepadSettings;
  readonly onEdit: () => void;
  /** 鼠标模式下显示位移区。 */
  readonly hasPad: boolean;
}

/** 两侧手柄之间的操作台：当前输入、锁定与位移区。 */
function Console({ session, view, settings, onEdit, hasPad }: ConsoleProps) {
  const { input, controller, ready } = view;
  const { device } = controller;
  const missing = device?.capabilities.unsupportedReason;
  const active = [
    ...input.buttons.map(actionLabel),
    ...view.locks.map((lock) => `${actionLabel(lock.button)}（${lock.confirmed ? "锁定" : "正在锁定"}）`),
  ];
  return (
    <div className="pl-console">
      {hasPad && isPointing(view) && (
        <PointerPad session={session} view={view} gain={settings.pointerGain} />
      )}
      <section className="pl-readout" aria-label="本地输入">
        <h3>本地输入</h3>
        <p className="pl-active" data-empty={active.length === 0 || undefined}>
          {active.length > 0 ? active.map((name) => <span key={name}>{name}</span>) : "没有按下的键"}
        </p>
        <dl>
          {(["left", "right"] as const).map((side) => (
            <div key={side}>
              <dt>{side === "left" ? "左摇杆" : "右摇杆"}</dt>
              <dd>横 {formatAxis(input.sticks[side].x)}</dd>
              <dd>纵 {formatAxis(input.sticks[side].y)}</dd>
            </div>
          ))}
        </dl>
      </section>
      <Locks session={session} view={view} durationMs={settings.lockDurationMs} />
      <div className="pl-actions">
        <button type="button" className="pl-button" disabled={!ready} onClick={() => session.releaseAll()}>
          全部松开
          {settings.keyboardEnabled && <kbd>Esc</kbd>}
        </button>
        <button type="button" className="pl-button" onClick={onEdit}>键位设置</button>
      </div>
      {missing && <p className="pl-hint">画成虚线的按键不可用：{missing}。</p>}
      {device?.capabilities.holdsOnLinkLoss && (
        <p className="pl-hint">这个设备断线后会一直按着最后的键。拔线前先按急停或断开；意外断线时，拔掉开发板的电。</p>
      )}
      {!ready && controller.connection === "disconnected" && device && (
        <p className="pl-hint">连接后可用鼠标、触屏或键盘操作。</p>
      )}
    </div>
  );
}

function formatAxis(value: number): string {
  return `${value < 0 ? "−" : "+"}${Math.abs(value).toFixed(2)}`;
}

function Locks({ session, view, durationMs }: { session: GamepadSession; view: SessionView; durationMs: number }) {
  const { locks, lockMode, ready } = view;
  useRerender(locks.length > 0);
  const now = performance.now();
  return (
    <section className="pl-locks" aria-label="锁定按住">
      <button
        type="button"
        className="pl-button pl-lock-toggle"
        aria-pressed={lockMode}
        disabled={!ready}
        onClick={() => session.setLockMode(!lockMode)}
      >
        锁定按住
      </button>
      <p className="pl-hint">
        {lockMode
          ? `按一个键把它锁住，最长 ${formatDuration(Math.min(durationMs, MAX_LOCK_MS))}。`
          : "打开后，按过的键会一直按住，再按一次松开。"}
      </p>
      {locks.length > 0 && (
        <ul>
          {locks.map((lock) => (
            <li key={lock.id}>
              <span>
                {actionLabel(lock.button)}
                {!lock.confirmed && <small>（等待设备确认）</small>}
              </span>
              <time>{formatDuration(lock.expiresAt - now)}</time>
              <button
                type="button"
                className="pl-button"
                aria-label={`松开${actionLabel(lock.button)}`}
                onClick={() => session.unlock(lock.button)}
              >
                松开
              </button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

function formatDuration(ms: number): string {
  const seconds = Math.max(0, Math.ceil(ms / 1000));
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

/** 倒计时期间定时重绘。到期由会话判断，这里只管显示。 */
function useRerender(active: boolean): void {
  const [, tick] = useState(0);
  useEffect(() => {
    if (!active) return;
    const timer = setInterval(() => tick((count) => count + 1), 500);
    return () => clearInterval(timer);
  }, [active]);
}

const isPointing = ({ controller }: SessionView): boolean =>
  controller.mode === "pointer" && controller.connection === "connected";

/** 拖动产生相对位移。不捕获系统鼠标，也不知道游戏指针在哪里。 */
function usePointerDrag(session: GamepadSession, active: boolean, gain: number) {
  const last = useRef(new Map<number, { x: number; y: number }>());
  const release = pointerRelease(session);
  // 拖动途中不能再拖或元素消失时，松开事件可能收不到，这里代为松开。
  useEffect(() => {
    if (!active) return;
    const dragging = last.current;
    return () => {
      for (const id of dragging.keys()) session.release(`pointer:${id}`);
      dragging.clear();
    };
  }, [session, active]);
  const end = (event: PointerEvent) => {
    if (last.current.delete(event.pointerId)) release.onPointerUp(event);
  };
  return {
    onPointerDown: (event: PointerEvent<HTMLElement>) => {
      if (event.button !== 0 || !active) return;
      // 画面上可能放着按钮和选择框。
      if ((event.target as Element).closest("button, select, input, a, summary")) return;
      event.currentTarget.setPointerCapture?.(event.pointerId);
      last.current.set(event.pointerId, { x: event.clientX, y: event.clientY });
      session.startPointer(`pointer:${event.pointerId}`);
    },
    onPointerMove: (event: PointerEvent) => {
      const previous = last.current.get(event.pointerId);
      if (!previous) return;
      last.current.set(event.pointerId, { x: event.clientX, y: event.clientY });
      session.movePointer(
        `pointer:${event.pointerId}`,
        (event.clientX - previous.x) * gain,
        (event.clientY - previous.y) * gain,
      );
    },
    onPointerUp: end,
    onPointerCancel: end,
    onLostPointerCapture: end,
  };
}

interface DragProps {
  readonly session: GamepadSession;
  readonly view: SessionView;
  readonly gain: number;
}

function PointerPad({ session, view, gain }: DragProps) {
  const drag = usePointerDrag(session, view.ready, gain);
  const { x, y } = view.input.pointer;
  return (
    <div
      className="pl-pad"
      role="img"
      aria-label="位移区，拖动移动游戏内指针"
      data-usable={view.ready || undefined}
      {...drag}
      onContextMenu={(event) => event.preventDefault()}
    >
      <span>在这里拖动，移动游戏内指针</span>
      <small>本地累计位移 {x}, {y}</small>
    </div>
  );
}

function Screen({
  session,
  view,
  gain,
  draggable,
  children,
}: DragProps & { readonly draggable: boolean; readonly children: ReactNode }) {
  const pointing = draggable && isPointing(view);
  const drag = usePointerDrag(session, pointing && view.ready, gain);
  const { x, y } = view.input.pointer;
  return (
    <div className="pl-screen" data-usable={(pointing && view.ready) || undefined} {...drag}>
      {children}
      {pointing && (
        <p className="pl-hint">
          在画面上拖动，移动游戏内指针。拖动的位置与游戏指针的位置无关。本地累计位移 <output>{x}, {y}</output>
        </p>
      )}
    </div>
  );
}
