interface Glyph {
  /** 占多宽，字高为 100。 */
  readonly width: number;
  readonly path?: string;
  readonly dots?: readonly (readonly [number, number])[];
}

/** 每个字是一条同样粗的线。上下出头的部分被裁掉，因此端头都是平的。 */
const GLYPHS: Readonly<Record<string, Glyph>> = {
  "0": { width: 60, path: "M30 9A21 21 0 0 1 51 30V70A21 21 0 0 1 9 70V30A21 21 0 0 1 30 9Z" },
  "1": { width: 36, path: "M-4 32L22 7V110M22 14V-10" },
  "2": { width: 58, path: "M9 35V30A20 20 0 0 1 49 30Q49 42 40 53L4 97M0 91H56" },
  "3": { width: 58, path: "M4 9H46L24.5 43.5H25.5A23.75 23.75 0 1 1 3.5 77" },
  "4": { width: 62, path: "M43 110V-10M41 -6L8.5 66H60" },
  "5": { width: 58, path: "M52 9H14V44H26A23.5 23.5 0 1 1 4 76" },
  "6": { width: 60, path: "M43 -4L10.9 58M30 47A22 22 0 1 1 29.9 47Z" },
  "7": { width: 54, path: "M3 9H46L18 108" },
  "8": { width: 60, path: "M30 9A19.5 19.5 0 1 1 29.9 9ZM30 47A22 22 0 1 1 29.9 47Z" },
  "9": { width: 60, path: "M17 104L49.1 42M30 9A22 22 0 1 1 29.9 9Z" },
  ":": { width: 26, dots: [[13, 34], [13, 76]] },
  ".": { width: 24, dots: [[12, 89]] },
  ",": { width: 26, path: "M17 78V92L6 112" },
  "-": { width: 44, path: "M4 56H40" },
  "×": { width: 50, path: "M6 32L44 80M44 32L6 80" },
  "°": { width: 38, path: "M19 9A10 10 0 1 1 18.9 9Z" },
  C: { width: 62, path: "M55 28A22 21 0 0 0 9 30V70A22 21 0 0 0 55 72" },
  O: { width: 62, path: "M31 9A22 22 0 0 1 53 31V69A22 22 0 0 1 9 69V31A22 22 0 0 1 31 9Z" },
  M: { width: 78, path: "M9 110V9L39 62L69 9V110" },
};

interface Props {
  children: string | number;
  /** 字高，单位为像素。 */
  size: number;
  /** 字与字的间隔、线的粗细，都以字高 100 计。小字要疏一些、细一些。 */
  gap?: number;
  weight?: number;
}

/** 自己画的数字，印在邮票上当面值，也用于坐标和串口号。画不出的内容照常用文字写。 */
export function Numeral({ children, size, gap = 7, weight = 18 }: Props) {
  const text = String(children);
  const set = typeset(text, gap);
  if (!set) {
    return (
      <span className="pl-numeral" style={{ fontSize: size }}>
        {text}
      </span>
    );
  }
  return (
    <span className="pl-numeral">
      <svg
        viewBox={`0 0 ${set.width} 100`}
        width={round((set.width * size) / 100)}
        height={size}
        aria-hidden="true"
      >
        <Figures set={set} weight={weight} />
      </svg>
      <span className="pl-unseen">{text}</span>
    </span>
  );
}

interface Typeset {
  readonly width: number;
  readonly glyphs: readonly { readonly x: number; readonly glyph: Glyph }[];
}

/** 排好每个字的位置。有一个字画不出来就返回 null。 */
export function typeset(text: string, gap: number): Typeset | null {
  let x = 0;
  const glyphs: { x: number; glyph: Glyph }[] = [];
  for (const char of text) {
    const glyph = Object.hasOwn(GLYPHS, char) ? GLYPHS[char] : undefined;
    if (!glyph) return null;
    glyphs.push({ x, glyph });
    x += glyph.width + gap;
  }
  return glyphs.length > 0 ? { width: x - gap, glyphs } : null;
}

export function Figures({ set, weight }: { set: Typeset; weight: number }) {
  return set.glyphs.map(({ x, glyph }, i) => (
    <svg key={i} x={x} width={glyph.width} height={100} viewBox={`0 0 ${glyph.width} 100`}>
      {glyph.path && (
        <path d={glyph.path} fill="none" stroke="currentColor" strokeWidth={weight} strokeMiterlimit={3} />
      )}
      {glyph.dots?.map(([cx, cy]) => (
        <circle key={cy} cx={cx} cy={cy} r={weight * 0.58} fill="currentColor" />
      ))}
    </svg>
  ));
}

const round = (value: number) => Math.round(value * 100) / 100;
