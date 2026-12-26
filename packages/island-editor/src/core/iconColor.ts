/** 从图标里取出能代表物件的颜色。 */

export interface Pixels {
  readonly width: number;
  readonly height: number;
  /** 每个像素依次为红、绿、蓝、不透明度，0 到 255。 */
  readonly data: ArrayLike<number>;
}

const OPAQUE = 200;
/** 比这更暗的像素多半是描边或缝隙，除非整个图标都这么暗。 */
const DARK = 0.32;
/** 色度分格的边长。同一种材料的明暗面色相接近，会落在相邻的格里。 */
const CHROMA_STEP = 0.025;

/**
 * 返回 `#rrggbb`，图标里没有不透明的像素时返回 null。
 * 先按色相归类，选像素最多的一类，再取它偏亮的一面：图标是斜视图，暗面是画上去的阴影，
 * 三维画面会自己打光。
 */
export function dominantColor(pixels: Pixels): string | null {
  const family = most(families(candidates(pixels)), (f) => f.length);
  return family && toHex(bright(family));
}

/**
 * 草木的两种颜色：枝叶，以及挂在上面的花或果。
 * 枝叶取最多的一类绿色，花果取剩下的里面面积大又鲜艳的一类。没有对应的颜色时为 null。
 */
export function plantColors(pixels: Pixels): { leaf: string | null; bloom: string | null } {
  const kinds = tones(pixels);
  const leaf = most(kinds, ({ tone, size }) => (isGreen(tone) ? size : 0));
  const bloom = most(kinds, ({ tone, size }) => {
    // 暗的多半是泥土和枝干。
    if (isGreen(tone) || tone[0] < 0.5) return 0;
    // 白花没有色度，按浅色花算。
    return size * striking(tone[0] > 0.88 ? Math.max(0.1, chroma(tone)) : chroma(tone));
  });
  return { leaf: leaf && toHex(leaf.tone), bloom: bloom && toHex(bloom.tone) };
}

/** 面积大又鲜艳的一种颜色，例如白墙上的屋顶、白布上的色条。整个图标都很淡时为 null。 */
export function vividColor(pixels: Pixels): string | null {
  const best = most(tones(pixels), ({ tone, size }) => size * striking(chroma(tone)));
  return best && toHex(best.tone);
}

/** 图标里的各类颜色与所占的比例。零星几个像素多半是描边混出来的，不算。 */
function tones(pixels: Pixels): { tone: Lab; size: number }[] {
  const all = candidates(pixels);
  return families(all)
    .map((family) => ({ tone: bright(family), size: family.length / all.length }))
    .filter(({ size }) => size >= 0.015);
}
const chroma = ([, a, b]: Lab): number => Math.hypot(a, b);
const striking = (vivid: number): number => (vivid < 0.05 ? 0 : vivid ** 2);

/** 按色相归类，每一类包含色度相邻的几格。同一个像素会出现在相邻的几类里。 */
function families(lab: readonly Lab[]): Lab[][] {
  const bins = new Map<string, Lab[]>();
  const at = (a: number, b: number) => `${a},${b}`;
  const cell = (v: number) => Math.round(v / CHROMA_STEP);
  for (const c of lab) {
    const key = at(cell(c[1]), cell(c[2]));
    const bin = bins.get(key);
    if (bin) bin.push(c);
    else bins.set(key, [c]);
  }
  return [...bins.keys()].map((key) => {
    const [a, b] = key.split(",").map(Number) as [number, number];
    const group: Lab[] = [];
    for (let da = -1; da <= 1; da++) {
      for (let db = -1; db <= 1; db++) {
        for (const c of bins.get(at(a + da, b + db)) ?? []) group.push(c);
      }
    }
    return group;
  });
}
function most<T>(items: readonly T[], score: (item: T) => number): T | null {
  let best: T | null = null;
  let high = 0;
  for (const item of items) {
    const value = score(item);
    if (value > high) [best, high] = [item, value];
  }
  return best;
}
/** 一类颜色里偏亮的一半的平均。 */
function bright(family: readonly Lab[]): Lab {
  const sorted = family.toSorted((p, q) => p[0] - q[0]);
  const upper = sorted.slice(Math.floor(sorted.length * 0.5), Math.ceil(sorted.length * 0.95));
  const mean = (i: 0 | 1 | 2) => upper.reduce((sum, c) => sum + c[i], 0) / upper.length;
  return [mean(0), mean(1), mean(2)];
}
function isGreen(tone: Lab): boolean {
  const hue = (Math.atan2(tone[2], tone[1]) * 180) / Math.PI;
  return hue > 108 && hue < 195 && chroma(tone) > 0.03;
}

/** 去掉透明像素、轮廓和深色线条后剩下的像素。剩得太少说明物件本来就细或暗，逐步放宽。 */
function candidates({ width, height, data }: Pixels): Lab[] {
  const solid = (x: number, y: number) =>
    x >= 0 && y >= 0 && x < width && y < height && data[(y * width + x) * 4 + 3]! >= OPAQUE;
  const edge = Math.max(1, Math.round(Math.max(width, height) / 48));
  const all: Lab[] = [];
  const inner: Lab[] = [];
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      if (!solid(x, y)) continue;
      const i = (y * width + x) * 4;
      const color = toLab(data[i]!, data[i + 1]!, data[i + 2]!);
      all.push(color);
      if (solid(x - edge, y) && solid(x + edge, y) && solid(x, y - edge) && solid(x, y + edge)) {
        inner.push(color);
      }
    }
  }
  const lit = inner.filter((c) => c[0] >= DARK);
  const enough = all.length * 0.12;
  if (lit.length >= enough) return lit;
  return inner.length >= enough ? inner : all;
}

type Lab = readonly [number, number, number];

const linear = Float64Array.from({ length: 256 }, (_, i) => {
  const c = i / 255;
  return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
});

/** OKLab：明度与色相分开，距离接近人眼看到的差别。 */
function toLab(red: number, green: number, blue: number): Lab {
  const [r, g, b] = [linear[red]!, linear[green]!, linear[blue]!];
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  return [
    0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
    1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
    0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
  ];
}

function toHex([lightness, a, b]: Lab): string {
  const l = (lightness + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const m = (lightness - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const s = (lightness - 0.0894841775 * a - 1.291485548 * b) ** 3;
  return [
    4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
    -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
    -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
  ].reduce((hex, value) => {
    const c = Math.min(1, Math.max(0, value));
    const byte = Math.round((c <= 0.0031308 ? c * 12.92 : 1.055 * c ** (1 / 2.4) - 0.055) * 255);
    return hex + byte.toString(16).padStart(2, "0");
  }, "#");
}
