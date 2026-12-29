import {
  useId,
  useRef,
  useState,
  useSyncExternalStore,
  type CSSProperties,
  type PointerEvent,
  type ReactNode,
} from "react";
import type { ControllerState, ControlMode, HeldInput, PadClient, PadState, StickSide } from "./client.ts";
import { Face, Half, describeHeld } from "./Drawing.tsx";
import { describePad, describeStopButton, type PadReport } from "./labels.ts";
import type { GamepadSession, SessionView } from "./session.ts";
import type { PadSize } from "./settings.ts";
import { SHEETS, type Box, type Sheet } from "./sheet.ts";
import { usePress } from "./usePress.ts";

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
  const sheet = SHEETS[size];
  const simulated = view.controller.device?.simulated ?? false;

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
      <svg className="pl-pad-sheet" viewBox={`0 0 ${sheet.width} ${sheet.height}`} aria-hidden="true">
        <path className="pl-pad-paper" fillRule="evenodd" d={sheet.paper} />
        <path className="pl-pad-foot" d={sheet.foot.paper} />
      </svg>
      <div
        className="pl-pad-stage"
        style={place(sheet, { x: 0, y: 0, width: sheet.width, height: sheet.foot.y })}
        data-covered={report.card !== null || undefined}
      >
        <Art sheet={sheet} controller={view.controller} held={held} moved={state.moved} />
        {report.card ? <Card {...report.card} simulated={simulated} /> : simulated && <Tag style={blank(sheet)} />}
      </div>
      <div className="pl-pad-strip" style={place(sheet, sheet.foot)}>
        {pointed && !state.stopping ? <Tools session={session} view={view} pad={pad} /> : <Status report={report} />}
        <StopButton session={session} view={view} width={sheet.stop.width / sheet.foot.width} />
      </div>
    </div>
  );
}

/** 以百分比写出的位置。窗口按屏幕缩放取整后可能差不到一个像素，这样文字和纸仍对得齐。 */
function place({ width, height }: Sheet, box: Box): CSSProperties {
  const share = (part: number, whole: number) => `${(part / whole) * 100}%`;
  return {
    left: share(box.x, width),
    top: share(box.y, height),
    width: share(box.width, width),
    height: share(box.height, height),
  };
}

/** 左边大票上的空处，贴模拟设备的标记。 */
function blank({ blank: { x, y }, width, foot }: Sheet): CSSProperties {
  return { left: `${(x / width) * 100}%`, top: `${(y / foot.y) * 100}%` };
}

function Tag({ style }: { style?: CSSProperties }) {
  return <span className="pl-pad-tag" style={style}>模拟设备</span>;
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

/** 说明有这么长时，小窗口要排得紧一些才放得下。后端最长的一条有 73 个字。 */
const LONG = 60;

function Card({ title, next, alarm, simulated }: NonNullable<PadReport["card"]> & { simulated: boolean }) {
  return (
    <div
      className="pl-pad-card"
      role="alert"
      data-alarm={alarm || undefined}
      data-long={next.length > LONG || undefined}
    >
      {/* 手柄被盖住了，标记挪到标题右边 */}
      {simulated && <Tag />}
      <strong>{title}</strong>
      <p>{next}</p>
    </div>
  );
}

interface StopButtonProps {
  readonly session: GamepadSession;
  readonly view: SessionView;
  /** 占白边的几分之几。 */
  readonly width: number;
}

function StopButton({ session, view, width }: StopButtonProps) {
  const { disabled, busy } = describeStopButton(view);
  const press = usePress(!disabled, () => void session.emergencyStop());
  return (
    <button
      {...press}
      type="button"
      className="pl-pad-stop"
      style={{ width: `${width * 100}%` }}
      disabled={disabled}
      aria-busy={busy}
      title="松开全部按键并停用设备。按住 Esc 一秒也可以"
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
        <path d="M1.4 2.4H14.6V13.6H1.4ZM3.2 7V11.8H12.8V7Z" fillRule="evenodd" />
      </IconButton>
      <IconButton label="关闭虚拟手柄" onClick={() => pad.close()}>
        <path d="M4.2 2.2 8 6 11.8 2.2 13.8 4.2 10 8 13.8 11.8 11.8 13.8 8 10 4.2 13.8 2.2 11.8 6 8 2.2 4.2Z" />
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

/** 图纸的格子，和电脑鼠标移动一格时图纸移动多少，与大票上的图用同一种单位。 */
const CELL = 28;
const SCROLL = 0.25;
const SHOULDERS = ["zl", "l", "r", "zr"] as const;

interface ArtProps {
  readonly sheet: Sheet;
  readonly controller: ControllerState;
  readonly held: HeldInput | null;
  readonly moved: PadState["moved"];
}

function Art({ sheet, controller: { mode, device }, held, moved }: ArtProps) {
  const grid = useId();
  const pointer = mode === "pointer";
  const buttons = device?.capabilities.buttons;
  const { scale, halves } = sheet;
  // 手柄向右移，看上去就是下面的图纸向左走。
  const shift = (distance: number) => -((distance * SCROLL) % CELL);

  const half = (side: StickSide) => {
    const { face, rail, print } = halves[side];
    return (
      <g className="pl-pad-ink">
        <rect className="pl-pad-face" {...face} />
        <rect className="pl-pad-rail" {...rail} />
        <g transform={`translate(${print.x} ${print.y}) scale(${scale})`}>
          <Half side={side} held={held} buttons={buttons} />
        </g>
      </g>
    );
  };
  const { torn, face: { x, y, width, height } } = halves.right;
  const [cx, cy] = [x + width / 2, y + height / 2];

  return (
    <svg
      className="pl-pad-art"
      viewBox={`0 0 ${sheet.width} ${sheet.foot.y}`}
      role="img"
      aria-label={describeHeld(held)}
    >
      <defs>
        <pattern
          id={grid}
          width={CELL}
          height={CELL}
          patternUnits="userSpaceOnUse"
          patternTransform={`scale(${scale}) translate(${shift(moved.x)} ${shift(moved.y)})`}
        >
          <path className="pl-pad-mat-line" d={`M${CELL} 0H0V${CELL}`} />
        </pattern>
      </defs>
      {SHOULDERS.map((button, i) => {
        const face = sheet.shoulders[i]!;
        return (
          <g
            key={button}
            className="pl-pad-ink pl-pad-shoulder"
            data-button={button}
            data-on={held?.buttons.includes(button) || undefined}
            data-missing={(buttons && !buttons.includes(button)) || undefined}
          >
            <rect className="pl-pad-face" {...face} />
            <Face button={button} x={face.x + face.width / 2} y={face.y + face.height / 2} size={face.height * 0.46} />
          </g>
        );
      })}
      {half("left")}
      {/* 用鼠标时，右边那枚撕下来放到图纸上。 */}
      <g className="pl-pad-mat" data-shown={pointer || undefined}>
        <path d={torn} />
        <path className="pl-pad-ink" d={torn} fill={`url(#${grid})`} />
      </g>
      <g
        className="pl-pad-half"
        data-torn={pointer || undefined}
        style={{
          transform: `translate(${cx}px, ${cy}px) ${pointer ? "rotate(4deg) scale(0.76)" : "rotate(0deg) scale(1)"} translate(${-cx}px, ${-cy}px)`,
        }}
      >
        <path className="pl-pad-shade" d={torn} />
        <path className="pl-pad-paper" d={torn} />
        {half("right")}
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
