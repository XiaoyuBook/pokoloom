import type { ControllerButton, HeldInput, StickSide } from "./client.ts";
import { STAMPS, STAMP_STICK, type StampKey } from "./layout.ts";
import { actionLabel } from "./settings.ts";

/** 不用文字的按键，画在以 0 0 为中心的 24 × 24 里。 */
const GLYPHS: Partial<Record<ControllerButton, string>> = {
  up: "M0-8 9 7H-9Z",
  down: "M0 8-9-7H9Z",
  left: "M-8 0 7-9V9Z",
  right: "M8 0-7 9V-9Z",
  minus: "M-10-3H10V3H-10Z",
  plus: "M-10-3H-3V-10H3V-3H10V3H3V10H-3V3H-10Z",
  home: "M0-11 12 1H8V11H2.5V4H-2.5V11H-8V1H-12Z",
  capture: "M-9 0A9 9 0 1 1 9 0A9 9 0 1 1-9 0Z",
};
const TEXT: Partial<Record<ControllerButton, string>> = {
  a: "A", b: "B", x: "X", y: "Y", l: "L", r: "R", zl: "ZL", zr: "ZR", c: "C",
  leftSl: "SL", leftSr: "SR", rightSl: "SL", rightSr: "SR",
};
/**
 * 字母与软件里自绘的数字是一套：一条同样粗的线，字高 100。上下出头的部分被裁掉，端头因此都是平的。
 * 不用系统字体，各台电脑上才一样，小到几个像素也分得清。
 */
const LETTERS: Readonly<Record<string, readonly [width: number, path: string]>> = {
  A: [66, "M7 110L33 2L59 110M15 73H51"],
  B: [62, "M9 9H29A18.75 18.75 0 0 1 29 46.5H9M9 46.5H30.5A22.25 22.25 0 0 1 30.5 91H9M9 0V100"],
  C: [62, "M53 32V30A22 21 0 0 0 9 30V70A22 21 0 0 0 53 70V68"],
  L: [52, "M9 0V91H52"],
  R: [62, "M9 100V9H31A20 20 0 0 1 31 49H9M27 49L54.5 110"],
  S: [58, "M50 31C49 16 41 9 29 9C17 9 9 16 9 27C9 39 18 44 29 48C41 52 50 58 50 71C50 84 41 91 29 91C16 91 8 84 7 69"],
  X: [66, "M6-10L60 110M60-10L6 110"],
  Y: [64, "M6-10L32 48L58-10M32 46V100"],
  Z: [58, "M5 9H43L14 91H55"],
};
const GAP = 10;

interface FaceProps {
  readonly button: ControllerButton;
  /** 中心。 */
  readonly x?: number;
  readonly y?: number;
  /** 字有多高。 */
  readonly size?: number;
}

/** 按键上印的字或图形。 */
export function Face({ button, x = 0, y = 0, size = 16 }: FaceProps) {
  const path = GLYPHS[button];
  if (path) {
    return <path className="pl-key-face" d={path} transform={`translate(${x} ${y}) scale(${size / 20})`} />;
  }
  const letters = [...(TEXT[button] ?? "")].flatMap((letter) => {
    const drawn = LETTERS[letter];
    return drawn ? [drawn] : [];
  });
  const width = letters.reduce((sum, [each]) => sum + each + GAP, -GAP);
  let at = -width / 2;
  return (
    <g className="pl-key-face" transform={`translate(${x} ${y}) scale(${size / 100})`}>
      {letters.map(([each, d], i) => {
        const left = at;
        at += each + GAP;
        return (
          <svg key={i} x={left} y={-50} width={each} height={100} viewBox={`0 0 ${each} 100`}>
            <path className="pl-key-letter" d={d} />
          </svg>
        );
      })}
    </g>
  );
}

/** 摇杆帽能离开中心多远。 */
const TRAVEL = 20;

interface HalfProps {
  readonly side: StickSide;
  readonly held: HeldInput | null;
  /** 设备有哪些按键，没有的画成一圈小点。 */
  readonly buttons: readonly ControllerButton[] | undefined;
}

/** 印在一枚大票上的半个手柄，只显示设备收到的输入。 */
export function Half({ side, held, buttons }: HalfProps) {
  const { stick, dish, keys } = STAMPS[side];
  const { x, y } = held?.sticks[side] ?? { x: 0, y: 0 };
  const tilted = x !== 0 || y !== 0;
  const [left, top] = [x * TRAVEL, -y * TRAVEL];
  return (
    <>
      {dish && <circle className="pl-pad-dish" cx={dish.x} cy={dish.y} r={dish.r} />}
      {keys.map((key) => (
        <Key key={key.button} {...key} held={held} buttons={buttons} />
      ))}
      <g
        className="pl-pad-stick"
        data-button={stick.press}
        data-on={held?.buttons.includes(stick.press) || undefined}
        data-tilted={tilted || undefined}
        transform={`translate(${stick.x} ${stick.y})`}
      >
        <circle className="pl-pad-stick-well" r={STAMP_STICK.well} />
        <circle className="pl-pad-stick-cap" r={STAMP_STICK.cap} cx={left} cy={top} />
        {tilted && (
          <path
            className="pl-pad-stick-arrow"
            d="M0-13 12 9 0 3.5-12 9Z"
            transform={`translate(${left} ${top}) rotate(${(Math.atan2(x, y) * 180) / Math.PI})`}
          />
        )}
      </g>
    </>
  );
}

/** 一个按键：按着的填成黄色，设备没有的只剩一圈小点。 */
function Key({
  button, x, y, shape, turn, face, held, buttons,
}: StampKey & Omit<HalfProps, "side">) {
  return (
    <g
      className="pl-pad-key"
      data-button={button}
      data-on={held?.buttons.includes(button) || undefined}
      data-missing={(buttons && !buttons.includes(button)) || undefined}
      transform={`translate(${x} ${y})`}
    >
      <path className="pl-pad-key-shape" d={shape} transform={turn ? `rotate(${turn})` : undefined} />
      {face !== undefined && <Face button={button} size={face} />}
    </g>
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
