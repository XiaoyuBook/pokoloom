import { type Pixels, type Plan, SURVEY, type Terrain } from "../core";

type Rgb = readonly [number, number, number];

/** 下标与 SURFACE 一致：草、沙、土、岩、路。 */
const LAND: readonly Rgb[] = [
  [170, 214, 82],
  [246, 230, 193],
  [221, 177, 123],
  [224, 182, 136],
  [240, 232, 212],
];
const SHALLOW: Rgb = [128, 222, 226];
const DEEP: Rgb = [62, 170, 222];
/** 样式表里地图底色 `--_sea` 与它一致。 */
const SEA = DEEP;
const PLANNED: Rgb = [217, 106, 0];
/** 未知的列是灰底斜条纹，矛盾的列是深色。与三维画面里的图案对应。 */
const UNKNOWN: readonly [Rgb, Rgb] = [
  [199, 204, 214],
  [128, 135, 153],
];
const CONFLICT: Rgb = [92, 26, 51];
/** 改正过的列是深蓝色；只有默认岛数据的列在平常的颜色上加疏点。 */
const EDITED: Rgb = [44, 62, 140];
const PRESET_DOT: Rgb = [92, 98, 112];

const mix = (a: Rgb, b: Rgb, t: number): Rgb => [
  a[0] + (b[0] - a[0]) * t,
  a[1] + (b[1] - a[1]) * t,
  a[2] + (b[2] - a[2]) * t,
];

/** 从正上方看的地形，每列一个像素。越高越亮，朝西北的坡受光，台阶因此看得出来。 */
export function paintTerrain(terrain: Terrain): Pixels {
  const { width, depth, sea } = terrain;
  const data = new Uint8ClampedArray(width * depth * 4);
  for (let z = 0; z < depth; z++) {
    for (let x = 0; x < width; x++) {
      const i = z * width + x;
      const ground = terrain.ground[i]!;
      const water = terrain.water[i]!;
      let color: Rgb;
      const state = terrain.survey?.[i] ?? SURVEY.clear;
      if (state === SURVEY.unknown) {
        color = UNKNOWN[(x + z) % 4 < 2 ? 0 : 1];
      } else if (state === SURVEY.conflict) {
        color = CONFLICT;
      } else if (state === SURVEY.edited) {
        color = EDITED;
      } else if (water > ground && !(terrain.undersea && state !== SURVEY.outside)) {
        color = water === sea ? mix(SHALLOW, SEA, Math.min(1, (sea - ground) / 4)) : SHALLOW;
      } else {
        const around = (dx: number, dz: number) =>
          terrain.inside(x + dx, z + dz) ? terrain.ground[i + dz * width + dx]! : ground;
        const slope = ground * 2 - around(-1, 0) - around(0, -1);
        const light = 0.94 + Math.min(0.12, ground * 0.005) + Math.max(-0.2, Math.min(0.1, slope * 0.05));
        const base = LAND[terrain.surface[i]!]!;
        color = [base[0] * light, base[1] * light, base[2] * light];
        // 整座岛在海里：照样看得出水底的地形，只是蒙着一层水色。
        if (water > ground) color = mix(color, SEA, 0.38);
      }
      if (state === SURVEY.preset && x % 4 === 0 && z % 4 === 0) color = mix(color, PRESET_DOT, 0.6);
      data.set([color[0], color[1], color[2], 255], i * 4);
    }
  }
  return { data, width, height: depth };
}

/** 在地形上标出规划了物件的列。 */
export function paintPlan(base: Pixels, plan: Plan): Uint8ClampedArray<ArrayBuffer> {
  const data = new Uint8ClampedArray(base.data);
  const { min } = plan.bounds;
  for (const piece of plan.pieces.values()) {
    const box = plan.boxOf(piece);
    const [x0, z0] = [box.min.x - min.x, box.min.z - min.z];
    for (let z = z0; z < z0 + box.size.z; z++) {
      for (let x = x0; x < x0 + box.size.x; x++) {
        const at = (z * base.width + x) * 4;
        [data[at], data[at + 1], data[at + 2]] = PLANNED;
      }
    }
  }
  return data;
}

/** 离中心最远的陆地有多远。圆形地图按它定比例，陆地不会被裁掉。 */
export function landReach({ width, depth, ground, sea }: Terrain): number {
  let reach = 1;
  for (let z = 0; z < depth; z++) {
    for (let x = 0; x < width; x++) {
      if (ground[z * width + x]! < sea) continue;
      const far = Math.hypot(
        Math.abs(x + 0.5 - width / 2) + 0.5,
        Math.abs(z + 0.5 - depth / 2) + 0.5,
      );
      reach = Math.max(reach, far);
    }
  }
  return reach;
}
