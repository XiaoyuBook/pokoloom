import { useEffect, useRef, useState, useSyncExternalStore, type PointerEvent } from "react";
import { MAX_LOCK_MS, type ControlMode, type StopResult } from "./client.ts";
import { ControllerHalf, pointerRelease } from "./ControllerHalf.tsx";
import type { GamepadSession, SessionNotice, SessionView, StopView } from "./session.ts";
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
  /** Host-level stop state; the session remains the source of truth. */
  readonly hostStop?: boolean;
}

export function VirtualGamepad({ session, settings, onSettingsChange, hostStop = false }: VirtualGamepadProps) {
  const view = useSyncExternalStore(session.subscribe, session.getView);
  const [ownSettings, setOwnSettings] = useState(DEFAULT_SETTINGS);
  const [editing, setEditing] = useState(false);
  const current = settings ?? ownSettings;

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
      {!hostStop && <StopBanner stop={view.stop} />}
      <Notice view={view} />
      {editing ? (
        <SettingsPanel settings={current} onChange={changeSettings} onClose={toggleEditing} />
      ) : (
        <div className="pl-sheet">
          <ControllerHalf
            side="left"
            session={session}
            view={view}
            bindings={current.keyboardEnabled ? current.bindings : null}
          />
          <Console session={session} view={view} settings={current} onEdit={toggleEditing} />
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
const CONNECTION_LABELS = {
  disconnected: "未连接",
  connecting: "正在连接",
  connected: "已连接",
  stopped: "急停后手动输入已停用",
} as const;

function Header({ session, view, hostStop }: { session: GamepadSession; view: SessionView; hostStop: boolean }) {
  const { connection, device, mode } = view.controller;
  const [wantedMode, setWantedMode] = useState<ControlMode>(mode);
  const modes = device?.capabilities.modes ?? [];
  const live = connection === "connected" || connection === "connecting";
  const stopping = view.stop?.phase === "pending";
  /** 急停之后连接可能仍在，但必须重新连接才能继续。 */
  const halted = connection === "stopped" || (
    connection !== "connecting" && view.stop !== null &&
    (view.stop.phase === "pending" || view.stop.cause === "emergencyStop")
  );
  const selected = live ? mode : modes.includes(wantedMode) ? wantedMode : (modes[0] ?? "gamepad");

  return (
    <header className="pl-header" data-host-stop={hostStop ? "" : undefined}>
      <div className="pl-device">
        <strong>{device ? device.name : "没有选择设备"}</strong>
        <span className="pl-muted">{device ? device.detail : "请先在设备设置里选择"}</span>
        {device?.simulated && <span className="pl-tag">模拟设备</span>}
      </div>
      <div className="pl-link" role="status" data-connection={halted ? "stopped" : connection}>
        <i aria-hidden="true" />
        {halted ? CONNECTION_LABELS.stopped : CONNECTION_LABELS[connection]}
      </div>
      <div className="pl-modes" role="group" aria-label="操作模式">
        {(["gamepad", "pointer"] as const).map((value) => (
          <button
            key={value}
            type="button"
            aria-pressed={selected === value}
            disabled={!modes.includes(value) || connection === "connecting" || stopping}
            title={
              device && !modes.includes(value)
                ? device.capabilities.unsupportedReason
                : connection === "connected" ? "切换模式会松开全部按键并重新连接" : undefined
            }
            onClick={() => {
              setWantedMode(value);
              if (connection === "connected" && !halted && value !== mode) void session.connect(value);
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
      {!hostStop && <button
        type="button"
        className="pl-stop"
        disabled={connection === "disconnected"}
        aria-busy={stopping}
        onClick={() => void session.emergencyStop()}
      >
        <strong>急停</strong>
        <small>
          {connection === "disconnected" ? "未连接" : stopping ? "正在发送" : "松键并停用"}
        </small>
      </button>}
    </header>
  );
}

const STOP_TEXT: Record<StopResult, { title: string; next: string }> = {
  firmwareProcessed: {
    title: "固件已处理松键",
    next: "这不代表游戏已收到，请看游戏画面确认。",
  },
  hostWritten: {
    title: "松键指令已写出，固件没有回应",
    next: "不能确定按键已松开。请看游戏画面，如果还在动，断开设备电源。",
  },
  unconfirmed: {
    title: "无法确认是否松键",
    next: "设备可能仍按着键。请立即断开设备电源，再重新连接。",
  },
};
const CAUSE_TEXT = { emergencyStop: "急停", disconnect: "断开", linkLost: "连接中断" } as const;

function StopBanner({ stop }: { stop: StopView | null }) {
  // 主动断开且一切正常时不打扰。
  const quiet =
    stop?.phase === "done" && stop.cause === "disconnect" && stop.result === "firmwareProcessed";
  return (
    <div className="pl-stop-live" role="alert">
      {stop?.phase === "pending" && (
        <p className="pl-banner" data-result="pending">
          <strong>急停：正在等待设备回应</strong>
          <span>还不能确定按键已松开。</span>
        </p>
      )}
      {stop?.phase === "done" && !quiet && (
        <p className="pl-banner" data-result={stop.result}>
          <strong>{`${CAUSE_TEXT[stop.cause]}：${STOP_TEXT[stop.result].title}`}</strong>
          <span>{STOP_TEXT[stop.result].next}</span>
        </p>
      )}
    </div>
  );
}

const NOTICE_TEXT: Record<SessionNotice, string> = {
  submitFailed: "刚才的输入没有得到确认，已清除本地输入和锁定。",
  busy: "刚才设备由自动施工占用，手动按键没有生效。",
  commandFailed: "操作没有完成，请再试一次。",
};

function Notice({ view }: { view: SessionView }) {
  const { controller, notice, releasePending } = view;
  const text = controller.error ?? (
    releasePending && notice === "submitFailed" ? "刚才的输入没有得到确认。" : notice && NOTICE_TEXT[notice]
  );
  return (
    <div role="status">
      {(text || releasePending) && (
        <p className="pl-notice">
          {text}
          {releasePending && " 已清除本地输入，正在等待设备确认（仅指控制端接收中立快照）。确认前不接受新按键。"}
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
}

/** 两侧手柄之间的操作台：当前输入、锁定与位移区。 */
function Console({ session, view, settings, onEdit }: ConsoleProps) {
  const { input, controller, ready } = view;
  const { device } = controller;
  const missing = device?.capabilities.unsupportedReason;
  const active = [...input.buttons.map(actionLabel), ...view.locks.map((lock) => `${actionLabel(lock.button)}（锁定）`)];
  return (
    <div className="pl-console">
      {controller.mode === "pointer" && controller.connection === "connected" && (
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
              <span>{actionLabel(lock.button)}</span>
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

function PointerPad({ session, view, gain }: { session: GamepadSession; view: SessionView; gain: number }) {
  const last = useRef(new Map<number, { x: number; y: number }>());
  const { x, y } = view.input.pointer;
  const release = pointerRelease(session);
  const end = (event: PointerEvent) => {
    last.current.delete(event.pointerId);
    release.onPointerUp(event);
  };
  return (
    <div
      className="pl-pad"
      role="img"
      aria-label="位移区，拖动移动游戏内指针"
      data-usable={view.ready || undefined}
      onPointerDown={(event) => {
        if (event.button !== 0 || !view.ready) return;
        event.currentTarget.setPointerCapture?.(event.pointerId);
        last.current.set(event.pointerId, { x: event.clientX, y: event.clientY });
        session.startPointer(`pointer:${event.pointerId}`);
      }}
      onPointerMove={(event) => {
        const previous = last.current.get(event.pointerId);
        if (!previous) return;
        last.current.set(event.pointerId, { x: event.clientX, y: event.clientY });
        session.movePointer(
          `pointer:${event.pointerId}`,
          (event.clientX - previous.x) * gain,
          (event.clientY - previous.y) * gain,
        );
      }}
      onPointerUp={end}
      onPointerCancel={end}
      onLostPointerCapture={end}
      onContextMenu={(event) => event.preventDefault()}
    >
      <span>在这里拖动，移动游戏内指针</span>
      <small>本地累计位移 {x}, {y}</small>
    </div>
  );
}
