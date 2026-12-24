import type { ControllerButton, HeldInput, StickSide } from "./client.ts";
import { HALVES, STICK_RADIUS, outline, silhouette } from "./layout.ts";
import { actionLabel } from "./settings.ts";

/** 不用文字的按键，画在以 0 0 为中心的 24 × 24 里。 */
const GLYPHS: Partial<Record<ControllerButton, string>> = {
  up: "M0-8 9 7H-9Z",
  down: "M0 8-9-7H9Z",
  left: "M-8 0 7-9V9Z",
  right: "M8 0-7 9V-9Z",
  minus: "M-8-2H8V2H-8Z",
  plus: "M-8-2H-2V-8H2V-2H8V2H2V8H-2V2H-8Z",
  home: "M0-10 11 1H7V9H-7V1H-11Z",
  capture: "M-7 0A7 7 0 1 1 7 0A7 7 0 1 1-7 0Z",
};
const TEXT: Partial<Record<ControllerButton, string>> = {
  a: "A", b: "B", x: "X", y: "Y", l: "L", r: "R", zl: "ZL", zr: "ZR", c: "C",
  leftSl: "SL", leftSr: "SR", rightSl: "SL", rightSr: "SR",
};

/** 按键上印的字或图形，中心在 `x` `y`。 */
export function Face({ button, x = 0, y = 0 }: { button: ControllerButton; x?: number; y?: number }) {
  const path = GLYPHS[button];
  return path ? (
    <path className="pl-face" d={path} transform={`translate(${x} ${y})`} />
  ) : (
    <text className="pl-face" x={x} y={y}>{TEXT[button]}</text>
  );
}

/** 摇杆帽能离开中心多远。 */
const TRAVEL = 20;

interface HalfProps {
  readonly side: StickSide;
  readonly held: HeldInput | null;
  /** 设备有哪些按键，没有的画成虚线。 */
  readonly buttons: readonly ControllerButton[] | undefined;
}

/** 半个手柄，只显示设备收到的输入。 */
export function Half({ side, held, buttons }: HalfProps) {
  const { body, rail, stick, keys } = HALVES[side];
  const on = (button: ControllerButton) => held?.buttons.includes(button) || undefined;
  const { x, y } = held?.sticks[side] ?? { x: 0, y: 0 };
  return (
    <>
      <path className="pl-rim" d={silhouette(side)} />
      <path className="pl-body" d={`${rail}${body}`} />
      {keys.map((key) => (
        <g
          key={key.button}
          className="pl-cap"
          data-button={key.button}
          data-on={on(key.button)}
          data-missing={(buttons && !buttons.includes(key.button)) || undefined}
        >
          <path className="pl-cap-shape" d={outline(key)} />
          <Face button={key.button} x={key.x} y={key.y} />
        </g>
      ))}
      <g
        className="pl-stick"
        data-button={stick.press}
        data-on={on(stick.press)}
        data-tilted={x !== 0 || y !== 0 || undefined}
        transform={`translate(${stick.x} ${stick.y})`}
      >
        <circle r={STICK_RADIUS} />
        <circle className="pl-stick-cap" r="30" cx={x * TRAVEL} cy={-y * TRAVEL} />
      </g>
    </>
  );
}

/** 用文字说明正在按着什么，给读屏软件和测试用。 */
export function describeHeld(held: HeldInput | null): string {
  if (!held) return "没有连接";
  const tilted = (["left", "right"] as const)
    .filter((side) => held.sticks[side].x !== 0 || held.sticks[side].y !== 0)
    .map((side) => (side === "left" ? "推着左摇杆" : "推着右摇杆"));
  return [...held.buttons.map(actionLabel), ...tilted].join("、") || "没有按下的键";
}
