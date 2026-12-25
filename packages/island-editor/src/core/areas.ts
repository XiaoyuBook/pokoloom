import type { Plot } from "./aim";
import { type Vec3, vec } from "./geometry";
import type { Plan } from "./plan";
import type { Place } from "./terrain";

/** 规划里建过东西的一处地方。 */
export interface BuiltArea {
  /** 这一处物件的中心，y 是最高处。 */
  readonly at: Vec3;
  readonly count: number;
}
/** 俯瞰时要标出来的地方。 */
export interface Landmark extends BuiltArea {
  /** 没有名字的只是建过东西。 */
  readonly name: string | null;
}

const BUCKET = 8;
/** 离中心不到这么远的算同一处，比一块地略大，一个村子不会分成好几处。 */
const TOGETHER = 24;

/** 把物件按远近归成几处。从最密的地方开始归，最多 `most` 处；大片建筑旁边零星的几件算进那一片。 */
export function builtAreas(plan: Plan, most = 12): BuiltArea[] {
  interface Bucket {
    count: number;
    x: number;
    z: number;
    top: number;
  }
  const buckets = new Map<string, Bucket>();
  for (const piece of plan.pieces.values()) {
    const { min, size } = plan.boxOf(piece);
    const [x, z] = [min.x + size.x / 2, min.z + size.z / 2];
    const key = `${Math.floor(x / BUCKET)},${Math.floor(z / BUCKET)}`;
    const bucket = buckets.get(key) ?? { count: 0, x: 0, z: 0, top: -Infinity };
    bucket.count++;
    bucket.x += x;
    bucket.z += z;
    bucket.top = Math.max(bucket.top, min.y + size.y);
    buckets.set(key, bucket);
  }
  const total = (group: readonly Bucket[]): Bucket => ({
    count: group.reduce((n, b) => n + b.count, 0),
    x: group.reduce((n, b) => n + b.x, 0),
    z: group.reduce((n, b) => n + b.z, 0),
    top: Math.max(...group.map((b) => b.top)),
  });
  let rest = [...buckets.values()].sort((a, b) => b.count - a.count);
  const areas: BuiltArea[] = [];
  while (rest.length > 0 && areas.length < most) {
    let group = [rest[0]!];
    let sum = group[0]!;
    // 最密的一格未必在正中，中心朝物件多的地方挪几次再定。
    for (let i = 0; i < 4; i++) {
      const [x, z] = [sum.x / sum.count, sum.z / sum.count];
      const near = rest.filter((b) => Math.hypot(b.x / b.count - x, b.z / b.count - z) <= TOGETHER);
      if (near.length === 0) break;
      group = near;
      sum = total(group);
    }
    const taken = new Set(group);
    rest = rest.filter((b) => !taken.has(b));
    const at = vec(sum.x / sum.count, sum.top, sum.z / sum.count);
    const host = areas.findIndex(
      (a) => a.count >= sum.count * 20 && Math.hypot(a.at.x - at.x, a.at.z - at.z) <= TOGETHER * 1.6,
    );
    if (host < 0) areas.push({ at, count: sum.count });
    else areas[host] = { at: areas[host]!.at, count: areas[host]!.count + sum.count };
  }
  return areas;
}

/** 有名字的地点，加上建过东西的地方。离得近的合成一个，标在建过的地方。 */
export function landmarks(plan: Plan): Landmark[] {
  const { min } = plan.bounds;
  const open = plan.terrain.places.map(({ name, at }): Landmark => ({
    name,
    at: vec(min.x + at.x + 0.5, min.y + at.y + 2, min.z + at.z + 0.5),
    count: 0,
  }));
  const built = builtAreas(plan).map(({ at, count }): Landmark => {
    const away = ({ at: place }: Landmark) => Math.hypot(place.x - at.x, place.z - at.z);
    const near = open.filter((place) => away(place) <= TOGETHER).sort((a, b) => away(a) - away(b))[0];
    if (near) open.splice(open.indexOf(near), 1);
    return { name: near?.name ?? null, at: vec(at.x, at.y + 0.5, at.z), count };
  });
  return [...open, ...built];
}

/** 地块里最常见的地面高度（绝对坐标），用作按层放置时的起始层。 */
export function groundLevel({ bounds: { min }, terrain }: Plan, plot: Plot): number {
  const seen = new Map<number, number>();
  let best = { y: 0, times: 0 };
  for (let z = 0; z < plot.depth; z++) {
    for (let x = 0; x < plot.width; x++) {
      const y = terrain.standing(plot.x - min.x + x, plot.z - min.z + z);
      const times = (seen.get(y) ?? 0) + 1;
      seen.set(y, times);
      if (times > best.times) best = { y, times };
    }
  }
  return best.y + min.y;
}

/** 离地块中心最近的地点。地形没有命名地点时为 null。 */
export function placeNear({ bounds: { min }, terrain }: Plan, plot: Plot): Place | null {
  const [x, z] = [plot.x - min.x + plot.width / 2, plot.z - min.z + plot.depth / 2];
  let best: Place | null = null;
  let nearest = Infinity;
  for (const place of terrain.places) {
    const away = Math.hypot(place.at.x + 0.5 - x, place.at.z + 0.5 - z);
    if (away < nearest) [best, nearest] = [place, away];
  }
  return best;
}
