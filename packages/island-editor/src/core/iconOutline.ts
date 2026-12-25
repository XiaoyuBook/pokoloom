import { distanceTransform } from "./distance";
import type { Pixels } from "./iconColor";

export interface Point2 {
  readonly x: number;
  readonly y: number;
}

/** 小于这个面积的碎块不要，单位为图标面积的比例。 */
const SPECK = 0.004;

/**
 * 沿图标不透明的部分向外扩 `margin` 个像素描一圈，像贴纸的白边。
 * 每一圈首尾相接，孔洞填平。坐标以像素为单位，左上角为原点，y 向下。
 */
export function iconOutline({ width, height, data }: Pixels, margin: number): Point2[][] {
  const pad = Math.ceil(margin) + 2;
  const [w, h] = [width + pad * 2, height + pad * 2];
  const distance = new Float64Array(w * h).fill(1e12);
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      if (data[(y * width + x) * 4 + 3]! > 127) distance[(y + pad) * w + x + pad] = 0;
    }
  }
  distanceTransform(distance, w, h);
  /** 大于 0 的部分在轮廓里。 */
  const field = (x: number, y: number) => margin - Math.sqrt(distance[y * w + x]!);

  // 每个采样方格里连出轮廓线段，里面始终在行进方向的同一侧，再首尾相接成圈。
  const next = new Map<string, { to: string; at: Point2 }>();
  const crossing = (ax: number, ay: number, bx: number, by: number) => {
    const [p, q] = [field(ax, ay), field(bx, by)];
    const t = p / (p - q);
    return {
      key: ax === bx ? `v${ax},${Math.min(ay, by)}` : `h${Math.min(ax, bx)},${ay}`,
      at: { x: ax + (bx - ax) * t + 0.5 - pad, y: ay + (by - ay) * t + 0.5 - pad },
    };
  };
  for (let y = 0; y + 1 < h; y++) {
    for (let x = 0; x + 1 < w; x++) {
      const ring = [
        [x, y],
        [x + 1, y],
        [x + 1, y + 1],
        [x, y + 1],
      ] as const;
      const inside = ring.map(([cx, cy]) => field(cx, cy) > 0);
      // 顺着四条边走一圈，从里到外记为出口，从外到里记为入口；出口接到下一个入口。
      const marks = ring.flatMap((from, i) => {
        const to = ring[(i + 1) % 4]!;
        if (inside[i] === inside[(i + 1) % 4]) return [];
        return [{ leaving: inside[i]!, ...crossing(...from, ...to) }];
      });
      marks.forEach((mark, i) => {
        if (!mark.leaving) return;
        const entry = marks[(i + 1) % marks.length]!;
        next.set(mark.key, { to: entry.key, at: mark.at });
      });
    }
  }

  const loops: Point2[][] = [];
  const smallest = width * height * SPECK;
  while (next.size > 0) {
    const loop: Point2[] = [];
    let [key] = next.keys();
    for (let step = next.get(key!); step; step = next.get(key!)) {
      next.delete(key!);
      loop.push(step.at);
      key = step.to;
    }
    // 孔洞的方向与外圈相反，面积为负。
    if (signedArea(loop) > smallest) loops.push(simplify(loop, 0.3));
  }
  return loops;
}

/** 外圈为正。 */
export function signedArea(loop: readonly Point2[]): number {
  let sum = 0;
  loop.forEach((p, i) => {
    const q = loop[(i + 1) % loop.length]!;
    sum += p.x * q.y - q.x * p.y;
  });
  return sum / 2;
}

/** 去掉偏离不到 `tolerance` 的点。 */
function simplify(loop: readonly Point2[], tolerance: number): Point2[] {
  // 先从离起点最远的点切成两段，闭合的圈才有两个固定的端点。
  const away = (p: Point2) => Math.hypot(p.x - loop[0]!.x, p.y - loop[0]!.y);
  let far = 0;
  loop.forEach((p, i) => {
    if (away(p) > away(loop[far]!)) far = i;
  });
  const kept = new Set([0, far]);
  const stack: [number, number][] = [
    [0, far],
    [far, loop.length],
  ];
  for (let span = stack.pop(); span; span = stack.pop()) {
    const [from, to] = span;
    const [a, b] = [loop[from]!, loop[to % loop.length]!];
    const length = Math.hypot(b.x - a.x, b.y - a.y) || 1;
    let [worst, at] = [tolerance, -1];
    for (let i = from + 1; i < to; i++) {
      const p = loop[i]!;
      const off = Math.abs((b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)) / length;
      if (off > worst) [worst, at] = [off, i];
    }
    if (at < 0) continue;
    kept.add(at);
    stack.push([from, at], [at, to]);
  }
  return [...kept].sort((p, q) => p - q).map((i) => loop[i]!);
}
