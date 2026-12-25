/** 示意小岛：由固定种子生成，每次都一样。布局是原创的，不对应游戏里的任何区域。 */

import { type Vec3, same, vec } from "./geometry";
import { type Decor, type DecorKind, type Place, SURFACE, Terrain } from "./terrain";

export const ISLAND_SIZE: Vec3 = vec(160, 64, 160);

const { x: W, z: D } = ISLAND_SIZE;
const SEA = 4;
/** 大片平地的高度，溪流和水潭的水面与它齐平。 */
const PLAIN = 6;

type Point = readonly [x: number, z: number];

/** 水从北面石山流下，经西边水潭入海。 */
const STREAM: readonly Point[] = [
  [57, 33],
  [62, 41],
  [68, 48],
  [70, 58],
  [62, 70],
  [50, 79],
  [40, 92],
  [31, 106],
  [22, 114],
  [6, 122],
];
const POOLS: readonly (readonly [...Point, radius: number])[] = [
  [70, 59, 5.5],
  [40, 93, 8.5],
];
const PATHS: readonly (readonly Point[])[] = [
  [
    [97, 136],
    [96, 122],
    [92, 112],
    [80, 104],
    [70, 92],
    [72, 78],
    [82, 66],
  ],
  [
    [92, 112],
    [108, 108],
    [120, 98],
    [122, 84],
  ],
];
const PLAZA: readonly [...Point, radius: number] = [92, 112, 5.2];

const PLACES: readonly (readonly [name: string, ...Point])[] = [
  ["中央草地", 98, 86],
  ["南沙滩", 84, 130],
  ["西树林", 40, 74],
  ["北石山", 56, 40],
  ["东海角", 134, 70],
];

let cached: Terrain | undefined;
export function demoIsland(): Terrain {
  return (cached ??= build());
}
/** 这个大小的规划可能是在示意小岛上做的。 */
export function landscapeFor(size: Vec3): Terrain | null {
  return same(size, ISLAND_SIZE) ? demoIsland() : null;
}

function build(): Terrain {
  const coarse = noise(11);
  const fine = noise(29);
  const land = new Float32Array(W * D);
  const ground = new Uint8Array(W * D);
  const water = new Uint8Array(W * D);
  const surface = new Uint8Array(W * D);

  for (let z = 0; z < D; z++) {
    for (let x = 0; x < W; x++) {
      const i = z * W + x;
      const inland = coast(x, z, coarse, fine);
      land[i] = inland;
      if (inland <= 0) {
        ground[i] = Math.max(0, Math.min(SEA - 1, Math.floor(SEA + inland * 24)));
        surface[i] = SURFACE.sand;
        continue;
      }
      // 南岸是宽阔的沙滩，其余海岸只有窄窄一条。
      const shore = 0.05 + 0.24 * ramp(z, 100, 126) * (0.7 + 0.6 * coarse.fbm(x / 20, z / 20));
      const hills = relief(x, z, coarse, fine) * ramp(inland, 0.015, 0.11);
      if (hills < 1 && inland < shore) {
        ground[i] = inland < shore * 0.5 ? SEA : SEA + 1;
        surface[i] = SURFACE.sand;
        continue;
      }
      ground[i] = PLAIN + Math.floor(hills);
      const bare = hills > 7 && fine.fbm(x / 11, z / 11) > 0.6;
      surface[i] = bare ? SURFACE.rock : SURFACE.turf;
    }
  }

  settle(ground, land);
  carveStream(ground, water, surface, land);
  for (let i = 0; i < ground.length; i++) {
    if (ground[i]! < SEA && water[i] === 0) water[i] = SEA;
  }
  pavePaths(ground, water, surface);

  const at = (x: number, z: number) => z * W + x;
  const places: Place[] = PLACES.map(([name, x, z]) => ({
    name,
    at: vec(x, ground[at(x, z)]!, z),
  }));
  return new Terrain({
    name: "示意小岛",
    width: W,
    depth: D,
    ground,
    water,
    surface,
    sea: SEA,
    floor: 0,
    places,
    decor: scatter(ground, water, surface, land),
  });
}

/** 离海岸多远：正数在岛上，负数在海里，岛中央接近 1。 */
function coast(x: number, z: number, coarse: Noise, fine: Noise): number {
  let r = Math.hypot((x - 80) / 69, (z - 80) / 64);
  r += (coarse.fbm(x / 30, z / 30) - 0.5) * 0.36;
  r += (fine.fbm(x / 10, z / 10) - 0.5) * 0.08;
  // 东边伸出海角，西南和东南各有一处海湾。
  r -= 0.32 * bump(x, z, 142, 66, 24);
  r += 0.5 * bump(x, z, 30, 146, 30);
  r += 0.34 * bump(x, z, 136, 122, 24);
  return 1 - r;
}

/** 平地以上的起伏，按台阶取整后才是方块高度。 */
function relief(x: number, z: number, coarse: Noise, fine: Noise): number {
  const rough = (coarse.fbm(x / 15 + 7, z / 15 + 3) - 0.5) * 0.7 + (fine.fbm(x / 6, z / 6) - 0.5) * 0.16;
  const north = terrace((1.02 - Math.hypot((x - 56) / 37, (z - 34) / 27) + rough) * 25, 4);
  const northeast = terrace((0.95 - Math.hypot((x - 104) / 24, (z - 28) / 19) + rough) * 13, 3);
  const cape = Math.min(
    6,
    terrace((1.05 - Math.hypot((x - 134) / 21, (z - 68) / 20) + rough * 0.5) * 15, 2),
  );
  // 西树林有一两格高低，靠近边缘逐渐变平。
  const grove = ramp(x, 72, 56) * ramp(z, 52, 66) * ramp(z, 130, 116);
  const woods = Math.floor((coarse.fbm(x / 17 + 40, z / 17) * 6 - 1.9) * grove);
  const hills = Math.max(0, north, northeast, cape, Math.min(2, woods));
  // 中央留出一整片平地，保证默认地块不用先平整。
  const open = ramp(Math.hypot((x - 97) / 27, (z - 88) / 23), 0.95, 1.2);
  return hills * open;
}

/** 每 `step` 格一级台阶，台阶之间偶尔有半级的岩架。 */
function terrace(height: number, step: number): number {
  const level = Math.floor(height / step);
  return level * step + (height / step - level > 0.78 ? Math.floor(step / 2) : 0);
}

/** 孤零零立着的一格削到邻居的高度，陷下去的一格填平。 */
function settle(ground: Uint8Array, land: Float32Array): void {
  for (let pass = 0; pass < 3; pass++) {
    const before = ground.slice();
    for (let z = 1; z < D - 1; z++) {
      for (let x = 1; x < W - 1; x++) {
        const i = z * W + x;
        if (land[i]! <= 0) continue;
        const around = [i - 1, i + 1, i - W, i + W].map((j) => before[j]!).sort((a, b) => a - b);
        // 至少两面有依靠才留着。
        if (before[i]! > around[2]!) ground[i] = around[2]!;
        else if (before[i]! < around[1]!) ground[i] = around[1]!;
      }
    }
  }
}

function carveStream(
  ground: Uint8Array,
  water: Uint8Array,
  surface: Uint8Array,
  land: Float32Array,
): void {
  const before = ground.slice();
  for (let z = 1; z < D - 1; z++) {
    for (let x = 1; x < W - 1; x++) {
      const i = z * W + x;
      if (land[i]! <= 0) continue;
      const near = distanceTo(STREAM, x, z);
      const pool = Math.min(...POOLS.map(([px, pz, r]) => Math.hypot(x - px, z - pz) / r));
      if (near > 1.5 && pool > 1) continue;
      // 水面与河岸齐平，台阶处自然落成瀑布。
      const level = before[i]!;
      if (level <= SEA) {
        ground[i] = SEA - 1;
        continue;
      }
      water[i] = level;
      ground[i] = level - (pool < 0.62 ? 2 : 1);
      surface[i] = SURFACE.sand;
    }
  }
  // 溪流拐弯时会贴着台阶边走，把低于水面的岸补高。
  for (let i = 0; i < water.length; i++) {
    if (water[i] === 0) continue;
    for (const j of [i - 1, i + 1, i - W, i + W]) {
      if (water[j] === 0 && land[j]! > 0) ground[j] = Math.max(ground[j]!, water[i]!);
    }
  }
}

function pavePaths(ground: Uint8Array, water: Uint8Array, surface: Uint8Array): void {
  const [px, pz, pr] = PLAZA;
  for (let z = 0; z < D; z++) {
    for (let x = 0; x < W; x++) {
      const i = z * W + x;
      if (water[i]! > 0 || ground[i]! < SEA) continue;
      const near = Math.min(...PATHS.map((path) => distanceTo(path, x, z)));
      if (near <= 1.3 || Math.hypot(x - px, z - pz) <= pr) surface[i] = SURFACE.path;
    }
  }
}

/** 按格子撒下草木，避开水、道路、坡边和彼此。 */
function scatter(
  ground: Uint8Array,
  water: Uint8Array,
  surface: Uint8Array,
  land: Float32Array,
): Decor[] {
  const decor: Decor[] = [];
  const taken = new Uint8Array(W * D);
  const patches = noise(53);

  const flat = (x: number, z: number, reach: number) => {
    const h = ground[z * W + x]!;
    for (let dz = -reach; dz <= reach; dz++) {
      for (let dx = -reach; dx <= reach; dx++) {
        const [cx, cz] = [x + dx, z + dz];
        if (cx < 0 || cz < 0 || cx >= W || cz >= D) return false;
        const i = cz * W + cx;
        if (ground[i] !== h || water[i] || taken[i] || surface[i] === SURFACE.path) return false;
      }
    }
    return true;
  };
  const sow = (
    kind: DecorKind,
    seed: number,
    spacing: number,
    reach: number,
    chance: (x: number, z: number, i: number) => number,
    scale: readonly [number, number],
  ) => {
    const dice = noise(seed);
    for (let gz = 0; gz * spacing < D; gz++) {
      for (let gx = 0; gx * spacing < W; gx++) {
        const x = Math.floor((gx + dice.at(gx, gz)) * spacing);
        const z = Math.floor((gz + dice.at(gx + 977, gz)) * spacing);
        if (x >= W || z >= D) continue;
        const i = z * W + x;
        if (dice.at(gx, gz + 977) >= chance(x, z, i) || !flat(x, z, reach)) continue;
        for (let dz = -reach; dz <= reach; dz++) {
          for (let dx = -reach; dx <= reach; dx++) taken[(z + dz) * W + x + dx] = 1;
        }
        const variant = dice.at(gx + 31, gz + 57);
        decor.push({
          kind,
          at: vec(x + 0.5, ground[i]!, z + 0.5),
          scale: scale[0] + (scale[1] - scale[0]) * dice.at(gx + 5, gz + 91),
          turn: variant * Math.PI * 2,
          variant,
        });
      }
    }
  };
  const turf = (i: number) => surface[i] === SURFACE.turf;
  const inMeadow = (x: number, z: number) => Math.hypot((x - 97) / 25, (z - 87) / 21) < 1;
  const inWoods = (x: number, z: number) => x < 64 && z > 56 && z < 126;

  sow("palm", 101, 6, 1, (_, z, i) => {
    const sandy = surface[i] === SURFACE.sand && ground[i]! > SEA;
    return sandy ? 0.55 : turf(i) && z > 112 && land[i]! < 0.34 ? 0.3 : 0;
  }, [0.9, 1.2]);
  sow("tree", 103, 4, 1, (x, z, i) => {
    if (!turf(i)) return 0;
    if (inMeadow(x, z)) return 0.02;
    if (inWoods(x, z)) return 0.85;
    return ground[i]! > PLAIN + 6 ? 0.2 : 0.26;
  }, [0.8, 1.3]);
  sow("rock", 107, 7, 0, (x, z, i) => {
    if (inMeadow(x, z)) return 0;
    return surface[i] === SURFACE.rock ? 0.6 : surface[i] === SURFACE.sand ? 0.2 : 0.16;
  }, [0.6, 1.3]);
  sow("bush", 109, 6, 0, (x, z, i) => (turf(i) ? (inMeadow(x, z) ? 0.06 : 0.4) : 0), [0.85, 1.25]);
  sow("flower", 113, 2, 0, (x, z, i) => {
    if (!turf(i)) return 0;
    const patch = patches.fbm(x / 13, z / 13);
    return patch > 0.6 ? 0.75 : patch > 0.54 ? 0.2 : 0.015;
  }, [0.8, 1.15]);
  sow("tuft", 127, 2, 0, (x, z, i) => (turf(i) ? (inMeadow(x, z) ? 0.1 : 0.26) : 0), [0.75, 1.2]);

  // 水面的草木另算：睡莲浮在水上，芦苇长在岸边。
  const dice = noise(131);
  for (let z = 1; z < D - 1; z++) {
    for (let x = 1; x < W - 1; x++) {
      const i = z * W + x;
      const level = water[i]!;
      if (level !== PLAIN) continue;
      const variant = dice.at(x, z);
      const banks = [i - 1, i + 1, i - W, i + W].filter((j) => water[j] === 0).length;
      const still = POOLS.some(([px, pz, r]) => Math.hypot(x - px, z - pz) < r);
      const base = { turn: variant * Math.PI * 14, variant };
      if (banks === 0 && still && dice.at(x + 400, z) < 0.14) {
        decor.push({ kind: "lily", at: vec(x + 0.5, level, z + 0.5), scale: 0.8 + variant * 0.5, ...base });
      } else if (banks > 0 && dice.at(x, z + 400) < 0.3) {
        decor.push({ kind: "reed", at: vec(x + 0.5, level, z + 0.5), scale: 0.8 + variant * 0.4, ...base });
      }
    }
  }
  return decor;
}

/** 点到折线的距离，按格子中心算。 */
function distanceTo(line: readonly Point[], x: number, z: number): number {
  let best = Infinity;
  for (let i = 0; i + 1 < line.length; i++) {
    const [ax, az] = line[i]!;
    const [bx, bz] = line[i + 1]!;
    const [dx, dz] = [bx - ax, bz - az];
    const t = Math.min(1, Math.max(0, ((x - ax) * dx + (z - az) * dz) / (dx * dx + dz * dz)));
    best = Math.min(best, Math.hypot(x - ax - dx * t, z - az - dz * t));
  }
  return best;
}

const ramp = (value: number, from: number, to: number): number => {
  const t = Math.min(1, Math.max(0, (value - from) / (to - from)));
  return t * t * (3 - 2 * t);
};
const bump = (x: number, z: number, cx: number, cz: number, radius: number): number =>
  1 - ramp(Math.hypot(x - cx, z - cz) / radius, 0, 1);

interface Noise {
  /** 整数点上的随机数，0 到 1。 */
  at(x: number, z: number): number;
  /** 连续的起伏，0 到 1，平均约 0.5。 */
  fbm(x: number, z: number): number;
}

function noise(seed: number): Noise {
  const at = (x: number, z: number) => {
    let h = Math.imul(x, 374761393) ^ Math.imul(z, 668265263) ^ Math.imul(seed, 1442695041);
    h = Math.imul(h ^ (h >>> 15), 2246822519);
    h = Math.imul(h ^ (h >>> 13), 3266489917);
    return ((h ^ (h >>> 16)) >>> 0) / 4294967296;
  };
  const value = (x: number, z: number) => {
    const [ix, iz] = [Math.floor(x), Math.floor(z)];
    const [fx, fz] = [ramp(x - ix, 0, 1), ramp(z - iz, 0, 1)];
    const near = at(ix, iz) + (at(ix + 1, iz) - at(ix, iz)) * fx;
    const far = at(ix, iz + 1) + (at(ix + 1, iz + 1) - at(ix, iz + 1)) * fx;
    return near + (far - near) * fz;
  };
  return {
    at,
    fbm: (x, z) =>
      (value(x, z) * 4 + value(x * 2 + 19, z * 2 + 7) * 2 + value(x * 4 + 5, z * 4 + 31)) / 7,
  };
}
