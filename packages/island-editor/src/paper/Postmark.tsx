import type { ReactNode } from "react";
import { Figures, typeset } from "./Numeral";

interface PostmarkProps {
  /** 上、中、下三行。中间一行压在横条上，多半是时间。 */
  top: string;
  middle: string;
  bottom: string;
  /** 缩小时三行都看不清，只写这两个字。 */
  brief: string;
  size?: number;
  /** 盖得有点歪，单位为度。 */
  tilt?: number;
}

const R = 32;

/** 盖好的邮戳：这件事已经办成，以及什么时候办的。只作装饰，意思由旁边的文字给出。 */
export function Postmark({ top, middle, bottom, brief, size = 68, tilt = -11 }: PostmarkProps) {
  const small = size < 56;
  const band = small ? 26 : 20;
  const half = Math.sqrt(R * R - (band * band) / 4);
  return (
    <svg
      className="pl-postmark"
      viewBox="0 0 68 68"
      width={size}
      height={size}
      style={{ rotate: `${tilt}deg` }}
      aria-hidden="true"
    >
      <circle cx="34" cy="34" r={R} fill="none" stroke="currentColor" strokeWidth={small ? 3.4 : 2.4} />
      <path
        fill="currentColor"
        d={`M${34 - half} ${34 - band / 2}H${34 + half}A${R} ${R} 0 0 1 ${34 + half} ${34 + band / 2}H${34 - half}A${R} ${R} 0 0 1 ${34 - half} ${34 - band / 2}Z`}
      />
      <g className="pl-postmark-band">
        <Line y={34} height={small ? 15 : 13.5} gap={9} size={small ? 20 : 14}>
          {small ? brief : middle}
        </Line>
      </g>
      {!small && (
        <>
          <Line y={15.4} height={10} gap={7} size={12}>
            {top}
          </Line>
          <Line y={52.6} height={10} gap={7} size={12}>
            {bottom}
          </Line>
        </>
      )}
    </svg>
  );
}

/** 居中的一行：能用自绘数字就用，否则用文字。 */
function Line({ children, y, height, gap, size }: {
  children: string;
  y: number;
  height: number;
  gap: number;
  size: number;
}) {
  const set = typeset(children, gap);
  if (!set) {
    return (
      <text x="34" y={y + size * 0.36} fontSize={size}>
        {children}
      </text>
    );
  }
  const scale = height / 100;
  return (
    <g transform={`translate(${34 - (set.width * scale) / 2} ${y - height / 2}) scale(${scale})`}>
      <Figures set={set} weight={17} />
    </g>
  );
}

/** 还没盖的地方：一圈小点，中间写着按下去会做什么。 */
export function Unmarked({ children, size = 68 }: { children: ReactNode; size?: number }) {
  return (
    <span className="pl-unmarked" style={{ width: size, height: size }}>
      <svg viewBox="0 0 68 68" aria-hidden="true">
        <circle cx="34" cy="34" r="31" />
      </svg>
      <span>{children}</span>
    </span>
  );
}

/** 横着划过邮票的波浪线，和邮戳是一套。 */
export function Waves() {
  const line = (y: number) => {
    let path = `M-40 ${y}`;
    for (let x = -40; x < 130; x += 32) path += "c5.6 -7 10.4 -7 16 0s10.4 7 16 0";
    return path;
  };
  return (
    <svg className="pl-waves" viewBox="0 0 118 64" aria-hidden="true">
      <path d={[8, 20, 32, 44, 56].map(line).join("")} />
    </svg>
  );
}
