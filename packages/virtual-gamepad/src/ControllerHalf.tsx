import type { CSSProperties, KeyboardEvent, PointerEvent } from "react";
import type { ControllerButton, StickSide } from "./client.ts";
import type { GamepadSession, SessionView } from "./session.ts";
import { actionLabel, keyLabel, type KeyBindings } from "./settings.ts";

/** 图纸坐标：每侧 240 × 560。`h` 省略时为圆形。 */
interface KeySpec {
  readonly button: ControllerButton;
  readonly face: string;
  readonly x: number;
  readonly y: number;
  readonly w: number;
  readonly h?: number;
  readonly shape?: "shoulder" | "rail" | "square";
}

interface HalfSpec {
  readonly name: string;
  readonly body: string;
  readonly rail: string;
  readonly stick: { readonly x: number; readonly y: number };
  readonly keys: readonly KeySpec[];
}

const HALVES: Record<StickSide, HalfSpec> = {
  left: {
    name: "左手柄",
    body: "M96 96H194V546H96A84 84 0 0 1 12 462V180A84 84 0 0 1 96 96Z",
    rail: "M194 120H232V522H194",
    stick: { x: 104, y: 210 },
    keys: [
      { button: "zl", face: "ZL", x: 104, y: 22, w: 180, h: 40, shape: "shoulder" },
      { button: "l", face: "L", x: 104, y: 68, w: 180, h: 40, shape: "shoulder" },
      { button: "minus", face: "−", x: 166, y: 126, w: 40 },
      { button: "ls", face: "按下", x: 44, y: 288, w: 44 },
      { button: "up", face: "▲", x: 110, y: 330, w: 50 },
      { button: "left", face: "◀", x: 60, y: 380, w: 50 },
      { button: "right", face: "▶", x: 160, y: 380, w: 50 },
      { button: "down", face: "▼", x: 110, y: 430, w: 50 },
      { button: "capture", face: "截图", x: 158, y: 500, w: 44, h: 44, shape: "square" },
      { button: "leftSl", face: "SL", x: 213, y: 210, w: 32, h: 100, shape: "rail" },
      { button: "leftSr", face: "SR", x: 213, y: 432, w: 32, h: 100, shape: "rail" },
    ],
  },
  right: {
    name: "右手柄",
    body: "M144 96H46V546H144A84 84 0 0 0 228 462V180A84 84 0 0 0 144 96Z",
    rail: "M46 120H8V522H46",
    stick: { x: 136, y: 368 },
    keys: [
      { button: "zr", face: "ZR", x: 136, y: 22, w: 180, h: 40, shape: "shoulder" },
      { button: "r", face: "R", x: 136, y: 68, w: 180, h: 40, shape: "shoulder" },
      { button: "plus", face: "+", x: 74, y: 126, w: 40 },
      { button: "x", face: "X", x: 136, y: 166, w: 50 },
      { button: "y", face: "Y", x: 86, y: 216, w: 50 },
      { button: "a", face: "A", x: 186, y: 216, w: 50 },
      { button: "b", face: "B", x: 136, y: 266, w: 50 },
      { button: "rs", face: "按下", x: 196, y: 448, w: 44 },
      { button: "home", face: "HOME", x: 82, y: 456, w: 50 },
      { button: "c", face: "C", x: 82, y: 512, w: 44, h: 44, shape: "square" },
      { button: "rightSr", face: "SR", x: 27, y: 210, w: 32, h: 100, shape: "rail" },
      { button: "rightSl", face: "SL", x: 27, y: 432, w: 32, h: 100, shape: "rail" },
    ],
  },
};
const STICK_RADIUS = 58;

function place(x: number, y: number, w: number, h: number): CSSProperties {
  return {
    left: `${((x - w / 2) / 240) * 100}%`,
    top: `${((y - h / 2) / 560) * 100}%`,
    width: `${(w / 240) * 100}%`,
    height: `${(h / 560) * 100}%`,
  };
}

/** 指针移出元素后仍归原来的按键管，直到松开、取消或丢失捕获。 */
function capture(event: PointerEvent<HTMLElement>): string {
  event.currentTarget.setPointerCapture?.(event.pointerId);
  return `pointer:${event.pointerId}`;
}

export function pointerRelease(session: GamepadSession) {
  const release = (event: PointerEvent) => session.release(`pointer:${event.pointerId}`);
  return { onPointerUp: release, onPointerCancel: release, onLostPointerCapture: release };
}

interface ControllerHalfProps {
  readonly side: StickSide;
  readonly session: GamepadSession;
  readonly view: SessionView;
  /** 键盘控制关闭时为 null，不显示键位提示。 */
  readonly bindings: KeyBindings | null;
}

export function ControllerHalf({ side, session, view, bindings }: ControllerHalfProps) {
  const half = HALVES[side];
  const capabilities = view.controller.device?.capabilities;
  return (
    <div className="pl-half" role="group" aria-label={half.name}>
      <svg className="pl-half-drawing" viewBox="0 0 240 560" aria-hidden="true">
        <path className="pl-half-rail" d={half.rail} />
        <path className="pl-half-body" d={half.body} />
      </svg>
      {half.keys.map((spec) => (
        <Key
          key={spec.button}
          spec={spec}
          session={session}
          view={view}
          hint={bindings?.[spec.button] ?? null}
          unsupported={
            capabilities && !capabilities.buttons.includes(spec.button)
              ? (capabilities.unsupportedReason ?? "当前设备没有这个按键")
              : null
          }
        />
      ))}
      <Stick side={side} spec={half.stick} session={session} view={view} bindings={bindings} />
    </div>
  );
}

interface KeyProps {
  readonly spec: KeySpec;
  readonly session: GamepadSession;
  readonly view: SessionView;
  readonly hint: string | null;
  readonly unsupported: string | null;
}

function Key({ spec, session, view, hint, unsupported }: KeyProps) {
  const { button, face, shape = "round" } = spec;
  const locked = view.locks.some((lock) => lock.button === button);
  const pressed = view.input.buttons.includes(button);
  const usable = view.ready && !unsupported;
  const label = actionLabel(button);
  const focusSource = `focus:${button}`;

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key !== " " && event.key !== "Enter") return;
    event.stopPropagation();
    event.preventDefault();
    if (!event.repeat && usable) session.press(focusSource, button);
  };

  return (
    <button
      type="button"
      className={`pl-key pl-key-${shape}`}
      style={place(spec.x, spec.y, spec.w, spec.h ?? spec.w)}
      data-state={unsupported ? "unsupported" : locked ? "locked" : pressed ? "pressed" : "idle"}
      aria-label={unsupported ? `${label}，不可用` : locked ? `${label}，已锁定` : label}
      aria-pressed={pressed || locked}
      aria-disabled={!usable}
      title={unsupported ?? label}
      onPointerDown={(event) => {
        if (event.button === 0 && usable) session.press(capture(event), button);
      }}
      {...pointerRelease(session)}
      onKeyDown={onKeyDown}
      onKeyUp={(event) => {
        if (event.key === " " || event.key === "Enter") session.release(focusSource);
      }}
      onBlur={() => session.release(focusSource)}
      onContextMenu={(event) => event.preventDefault()}
    >
      <span className="pl-key-face" data-long={face.length > 2 || undefined}>{face}</span>
      {hint && !unsupported && <kbd className="pl-key-hint">{keyLabel(hint)}</kbd>}
    </button>
  );
}

interface StickProps {
  readonly side: StickSide;
  readonly spec: { readonly x: number; readonly y: number };
  readonly session: GamepadSession;
  readonly view: SessionView;
  readonly bindings: KeyBindings | null;
}

function Stick({ side, spec, session, view, bindings }: StickProps) {
  const position = view.input.sticks[side];
  const moved = position.x !== 0 || position.y !== 0;

  const read = (event: PointerEvent<HTMLElement>) => {
    const box = event.currentTarget.getBoundingClientRect();
    // 帽子的行程比底座小，推到帽子的行程边缘即为满幅。
    const travel = (box.width / 2) * 0.7 || 1;
    return {
      x: (event.clientX - box.left - box.width / 2) / travel,
      y: -(event.clientY - box.top - box.height / 2) / travel,
    };
  };

  return (
    <div
      className="pl-stick"
      style={place(spec.x, spec.y, STICK_RADIUS * 2, STICK_RADIUS * 2)}
      role="img"
      aria-label={`${side === "left" ? "左" : "右"}摇杆，拖动控制，横 ${position.x.toFixed(2)}，纵 ${position.y.toFixed(2)}`}
      data-state={moved ? "pressed" : "idle"}
      data-usable={view.ready || undefined}
      onPointerDown={(event) => {
        if (event.button !== 0 || !view.ready) return;
        const { x, y } = read(event);
        session.startStick(capture(event), side, x, y);
      }}
      onPointerMove={(event) => {
        const { x, y } = read(event);
        session.moveStick(`pointer:${event.pointerId}`, x, y);
      }}
      {...pointerRelease(session)}
      onContextMenu={(event) => event.preventDefault()}
    >
      {bindings &&
        (["up", "down", "left", "right"] as const).map((direction) => {
          const code = bindings[`${side}Stick.${direction}`];
          return code && (
            <kbd key={direction} className={`pl-stick-hint pl-stick-hint-${direction}`}>
              {keyLabel(code)}
            </kbd>
          );
        })}
      <span
        className="pl-stick-cap"
        style={{ transform: `translate(${position.x * 50}%, ${-position.y * 50}%)` }}
      />
    </div>
  );
}
