import { useId, useRef, useState, useSyncExternalStore, type PointerEvent, type ReactNode } from "react";
import type { ControllerState, ControlMode, HeldInput, PadClient, PadState } from "./client.ts";
import { Half, describeHeld } from "./Drawing.tsx";
import { HALF, JOIN } from "./layout.ts";
import { describePad, describeStopButton, type PadReport } from "./labels.ts";
import type { GamepadSession, SessionView } from "./session.ts";
import type { PadSize } from "./settings.ts";

export interface PadProps {
  readonly session: GamepadSession;
  readonly pad: PadClient;
  readonly size: PadSize;
}

/**
 * 悬浮窗的全部内容：只显示手柄此刻的状态，操作全靠电脑的键盘和鼠标。
 *
 * 左键单击继续或暂停，左键或右键拖动，右键单击回到初始位置，中键关闭。
 */
export function Pad({ session, pad, size }: PadProps) {
  const view = useSyncExternalStore(session.subscribe, session.getView);
  const held = useSyncExternalStore(session.subscribeHeld, session.getHeld);
  const state = useSyncExternalStore(
    (listener) => pad.subscribe(listener),
    () => pad.getState(),
  );
  const [hovered, setHovered] = useState(false);
  const report = describePad(view, state, held?.pointerAsleep ?? false);
  const gestures = useGestures(pad, () => {
    if (report.click === "showMain") pad.showMain();
    else if (report.click) pad.enter(report.click);
  });
  // 鼠标归主机期间，光标停在悬浮窗里，不算用户指着它。
  const pointed = hovered && state.grab !== "all";

  return (
    <div
      className="pl-pad"
      data-size={size}
      data-grab={state.grab}
      data-stopping={state.stopping || undefined}
      onPointerEnter={() => setHovered(true)}
      onPointerLeave={() => setHovered(false)}
      onContextMenu={(event) => event.preventDefault()}
      {...gestures}
    >
      <div className="pl-pad-stage" data-covered={report.card !== null || undefined}>
        <Art controller={view.controller} held={held} moved={state.moved} />
        {view.controller.device?.simulated && <span className="pl-pad-tag">模拟设备</span>}
        {report.card && <Card {...report.card} />}
      </div>
      <div className="pl-pad-strip">
        {pointed && !state.stopping ? <Tools session={session} view={view} pad={pad} /> : <Status report={report} />}
        <StopButton session={session} view={view} />
      </div>
    </div>
  );
}

function Status({ report: { label, hint } }: { report: PadReport }) {
  return (
    <p className="pl-pad-status" role="status">
      <strong>{label}</strong>
      {/* 放不下时整段换到下一行，被裁掉 */}
      <span>{hint}</span>
    </p>
  );
}

function Card({ title, next, alarm }: NonNullable<PadReport["card"]>) {
  return (
    <div className="pl-pad-card" role="alert" data-alarm={alarm || undefined}>
      <strong>{title}</strong>
      <p>{next}</p>
    </div>
  );
}

function StopButton({ session, view }: { session: GamepadSession; view: SessionView }) {
  const { disabled, busy } = describeStopButton(view);
  return (
    <button
      type="button"
      className="pl-pad-stop"
      disabled={disabled}
      aria-busy={busy}
      title="松开全部按键并停用设备。按住 Esc 一秒也可以"
      onClick={() => void session.emergencyStop()}
    >
      急停
    </button>
  );
}

function Tools({ session, view, pad }: { session: GamepadSession; view: SessionView; pad: PadClient }) {
  const { mode, device } = view.controller;
  const supports = (value: ControlMode) => device?.capabilities.modes.includes(value) ?? false;
  return (
    <div className="pl-pad-tools">
      <div className="pl-pad-modes" role="group" aria-label="控制方式">
        {(["gamepad", "pointer"] as const).map((value) => (
          <button
            key={value}
            type="button"
            aria-pressed={mode === value}
            disabled={!view.ready || !supports(value)}
            title={
              !supports(value) ? device?.capabilities.unsupportedReason
              : value === "gamepad" ? "只用键盘" : "键盘加鼠标"
            }
            onClick={() => void session.setMode(value)}
          >
            {value === "gamepad" ? "键盘" : "键鼠"}
          </button>
        ))}
      </div>
      <IconButton label="打开主窗口" onClick={() => pad.showMain()}>
        <path d="M2.5 3.5h11v9h-11zM2.5 6.5h11" />
      </IconButton>
      <IconButton label="关闭虚拟手柄" onClick={() => pad.close()}>
        <path d="M4 4l8 8M12 4l-8 8" />
      </IconButton>
    </div>
  );
}

function IconButton({ label, onClick, children }: { label: string; onClick: () => void; children: ReactNode }) {
  return (
    <button type="button" className="pl-pad-icon" aria-label={label} title={label} onClick={onClick}>
      <svg viewBox="0 0 16 16" aria-hidden="true">{children}</svg>
    </button>
  );
}

// ---- 手柄图 ----

/** 外圈的描边伸出版面 6。 */
const STAGE = { width: 566, height: HALF.height + 12 } as const;
/** 两侧手柄的左边缘。用鼠标时右侧取下来，放到图纸垫上。 */
const PLACES = {
  gamepad: { left: 51, right: 51 + JOIN },
  pointer: { left: 4, right: 291 },
} as const;
const MAT = { x: 254, y: 4, width: 308, height: 392, rx: 12 } as const;
/** 图纸的格子，和电脑鼠标移动一格时图纸移动多少。 */
const CELL = 28;
const SCROLL = 0.25;

interface ArtProps {
  readonly controller: ControllerState;
  readonly held: HeldInput | null;
  readonly moved: PadState["moved"];
}

function Art({ controller: { mode, device }, held, moved }: ArtProps) {
  const grid = useId();
  const pointer = mode === "pointer";
  const buttons = device?.capabilities.buttons;
  // 手柄向右移，看上去就是下面的图纸向左走。
  const shift = (distance: number) => -((distance * SCROLL) % CELL);
  const at = PLACES[mode];
  return (
    <svg
      className="pl-pad-art"
      viewBox={`0 -6 ${STAGE.width} ${STAGE.height}`}
      role="img"
      aria-label={describeHeld(held)}
    >
      <defs>
        <pattern
          id={grid}
          width={CELL}
          height={CELL}
          patternUnits="userSpaceOnUse"
          patternTransform={`translate(${shift(moved.x)} ${shift(moved.y)})`}
        >
          <path className="pl-mat-line" d={`M${CELL} 0H0V${CELL}`} />
        </pattern>
      </defs>
      <g className="pl-mat" data-shown={pointer || undefined}>
        <rect {...MAT} />
        <rect {...MAT} fill={`url(#${grid})`} />
      </g>
      <g className="pl-art-half" style={{ transform: `translateX(${at.left}px)` }}>
        <Half side="left" held={held} buttons={buttons} />
      </g>
      <g className="pl-art-half" style={{ transform: `translateX(${at.right}px)` }}>
        <Half side="right" held={held} buttons={buttons} />
      </g>
    </svg>
  );
}

// ---- 手势 ----

/** 移动不到这么远算单击。 */
const DRAG_START = 4;

/** 按钮只响应左键，其余的手势在哪里都有效。 */
function useGestures(pad: PadClient, onClick: () => void) {
  const press = useRef<{ button: number; x: number; y: number; dragging: boolean } | null>(null);
  const end = () => void (press.current = null);
  return {
    onPointerDown(event: PointerEvent<HTMLElement>) {
      const { button, screenX: x, screenY: y } = event;
      // 免得中键变成自动滚动。
      if (button === 1) event.preventDefault();
      if (button > 2 || (button === 0 && (event.target as Element).closest("button"))) return;
      press.current = { button, x, y, dragging: false };
      event.currentTarget.setPointerCapture?.(event.pointerId);
      if (button !== 1) pad.drag(true);
    },
    onPointerMove(event: PointerEvent<HTMLElement>) {
      const from = press.current;
      if (!from || from.button === 1) return;
      from.dragging ||= Math.hypot(event.screenX - from.x, event.screenY - from.y) >= DRAG_START;
      if (from.dragging) pad.drag(false);
    },
    onPointerUp() {
      const from = press.current;
      end();
      if (!from || from.dragging) return;
      if (from.button === 0) onClick();
      else if (from.button === 1) pad.close();
      else pad.reset();
    },
    onPointerCancel: end,
  };
}
