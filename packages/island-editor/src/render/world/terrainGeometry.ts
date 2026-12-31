import { BufferAttribute, BufferGeometry } from "three";
import type { Terrain } from "../../core";

/** 方块外露棱边的圆角半径。 */
export const BEVEL = 0.09;
/** 平面略微外扩，盖住与相邻圆角面之间的细缝。 */
const LAP = 0.0015;

/** 角上被挡住几格，对应多暗。 */
const SHADE = [132, 178, 218, 255] as const;

/** 顶点缓冲。容量不够时翻倍。 */
class Vertices {
  position = new Float32Array(3 * 4096);
  normal = new Int8Array(4 * 4096);
  /**
   * 第二项是列的高度，第三项是边角的明暗，第四项是不是切口（0 是，255 不是），第一项不用。
   * 地表种类和洼地的明暗按列记在地面图里，同高的面因此可以合并。
   */
  cell = new Uint8Array(4 * 4096);
  index = new Uint32Array(6 * 4096);
  count = 0;
  indices = 0;
  top = 0;
  sliced = false;

  vertex(
    x: number,
    y: number,
    z: number,
    nx: number,
    ny: number,
    nz: number,
    shade: number,
  ): number {
    const at = this.count++;
    if (at * 3 === this.position.length) {
      this.position = grow(this.position);
      this.normal = grow(this.normal);
      this.cell = grow(this.cell);
    }
    this.position[at * 3] = x;
    this.position[at * 3 + 1] = y;
    this.position[at * 3 + 2] = z;
    this.normal[at * 4] = nx * 127;
    this.normal[at * 4 + 1] = ny * 127;
    this.normal[at * 4 + 2] = nz * 127;
    this.cell[at * 4] = 0;
    this.cell[at * 4 + 1] = this.top;
    this.cell[at * 4 + 2] = shade;
    this.cell[at * 4 + 3] = this.sliced ? 0 : 255;
    return at;
  }
  triangle(a: number, b: number, c: number): void {
    if (this.indices + 3 > this.index.length) this.index = grow(this.index);
    this.index[this.indices++] = a;
    this.index[this.indices++] = b;
    this.index[this.indices++] = c;
  }
  /** 四个角按逆时针给出。`flip` 换一条对角线，让明暗过渡不出现折痕。 */
  quad(a: number, b: number, c: number, d: number, flip = false): void {
    if (flip) {
      this.triangle(b, c, d);
      this.triangle(b, d, a);
    } else {
      this.triangle(a, b, c);
      this.triangle(a, c, d);
    }
  }
  build(): BufferGeometry {
    const g = new BufferGeometry();
    const n = this.count;
    g.setAttribute("position", new BufferAttribute(this.position.slice(0, n * 3), 3));
    g.setAttribute("normal", new BufferAttribute(this.normal.slice(0, n * 4), 4, true));
    g.setAttribute("cell", new BufferAttribute(this.cell.slice(0, n * 4), 4));
    g.setIndex(new BufferAttribute(this.index.slice(0, this.indices), 1));
    g.computeBoundingSphere();
    return g;
  }
}

function grow<T extends Float32Array | Int8Array | Uint8Array | Uint32Array>(old: T): T {
  const next = new (old.constructor as new (length: number) => T)(old.length * 2);
  next.set(old);
  return next;
}

/** 列数超过它的地形不做圆角：几百格见方的岛，圆角要多出几倍的三角形，远看又看不出来。 */
export const PLAIN_COLUMNS = 40_000;

/**
 * 把地形切成若干块，每块一个几何体，便于剔除画面外的部分。
 * `plain` 为真时不做圆角，相连的同高的顶面合成一个面，侧面也一样。
 */
export function terrainGeometries(
  terrain: Terrain,
  plain = terrain.width * terrain.depth > PLAIN_COLUMNS,
): BufferGeometry[] {
  const { width, depth } = terrain;
  const step = Math.max(32, Math.ceil(Math.max(width, depth) / 8));
  const mesher = new Mesher(terrain, plain);
  const chunks: BufferGeometry[] = [];
  for (let z = 0; z < depth; z += step) {
    for (let x = 0; x < width; x += step) {
      const geometry = mesher.chunk(x, z, Math.min(width, x + step), Math.min(depth, z + step));
      if (geometry) chunks.push(geometry);
    }
  }
  return chunks;
}

/** 只看低处时，把高出 `level` 的地面切平，补上切口。没有更高的地面时返回 null。 */
export function cutGeometry(terrain: Terrain, level: number): BufferGeometry | null {
  const out = new Vertices();
  const { width, depth, ground } = terrain;
  out.sliced = true;
  out.top = level;
  for (let z = 0; z < depth; z++) {
    for (let x = 0; x < width; x++) {
      if (ground[z * width + x]! <= level) continue;
      const from = x;
      while (x + 1 < width && ground[z * width + x + 1]! > level) x++;
      const v = (px: number, pz: number) => out.vertex(px, level, pz, 0, 1, 0, 255);
      out.quad(v(from, z), v(from, z + 1), v(x + 1, z + 1), v(x + 1, z));
    }
  }
  return out.count > 0 ? out.build() : null;
}

/** 四个方向，每一项是朝外的方向；从外面看过去，右手边是 (dz, -dx)。 */
const SIDES = [
  [0, 1],
  [1, 0],
  [0, -1],
  [-1, 0],
] as const;

class Mesher {
  #out = new Vertices();

  constructor(
    readonly terrain: Terrain,
    readonly plain = false,
  ) {}

  chunk(x0: number, z0: number, x1: number, z1: number): BufferGeometry | null {
    this.#out = new Vertices();
    if (this.plain) this.#merged(x0, z0, x1, z1);
    else this.#tiles(x0, z0, x1, z1);
    return this.#out.count > 0 ? this.#out.build() : null;
  }

  /** 整块都平坦时合成一个面，否则一分为四，直到单格。 */
  #tiles(x0: number, z0: number, x1: number, z1: number): void {
    if (x1 - x0 > 1 && z1 - z0 > 1 && this.#uniform(x0, z0, x1, z1)) {
      this.#flat(x0, z0, x1, z1);
      return;
    }
    if (x1 - x0 <= 1 && z1 - z0 <= 1) {
      if (x1 > x0 && z1 > z0) this.#column(x0, z0);
      return;
    }
    const mx = x1 - x0 > 1 ? (x0 + x1) >> 1 : x1;
    const mz = z1 - z0 > 1 ? (z0 + z1) >> 1 : z1;
    this.#tiles(x0, z0, mx, mz);
    if (mx < x1) this.#tiles(mx, z0, x1, mz);
    if (mz < z1) this.#tiles(x0, mz, mx, z1);
    if (mx < x1 && mz < z1) this.#tiles(mx, mz, x1, z1);
  }

  #uniform(x0: number, z0: number, x1: number, z1: number): boolean {
    const { terrain: t } = this;
    const height = t.ground[z0 * t.width + x0]!;
    for (let z = z0 - 1; z <= z1; z++) {
      for (let x = x0 - 1; x <= x1; x++) {
        if (t.height(x, z) !== height) return false;
      }
    }
    return true;
  }

  #begin(x: number, z: number): number {
    const { terrain: t } = this;
    return (this.#out.top = t.ground[z * t.width + x]!);
  }

  #flat(x0: number, z0: number, x1: number, z1: number): void {
    const y = this.#begin(x0, z0);
    const out = this.#out;
    const v = (x: number, z: number) => out.vertex(x, y, z, 0, 1, 0, 255);
    out.quad(
      v(x0 - LAP, z0 - LAP),
      v(x0 - LAP, z1 + LAP),
      v(x1 + LAP, z1 + LAP),
      v(x1 + LAP, z0 - LAP),
    );
  }

  #column(x: number, z: number): void {
    const { terrain: t } = this;
    const y = this.#begin(x, z);
    this.#cap(x, y, z);
    for (const [dx, dz] of SIDES) {
      const below = t.height(x + dx, z + dz);
      for (let level = below; level < y; level++) {
        this.#wall(x, level, z, dx, dz, below, y);
      }
    }
  }

  /** 不做圆角的一块：顶面合成尽量大的矩形，侧面沿墙连成长条。 */
  #merged(x0: number, z0: number, x1: number, z1: number): void {
    const { terrain: t } = this;
    const out = this.#out;
    const alike = (x: number, z: number, i: number) => t.ground[z * t.width + x] === t.ground[i];
    const wide = x1 - x0;
    const done = new Uint8Array(wide * (z1 - z0));
    for (let z = z0; z < z1; z++) {
      for (let x = x0; x < x1; x++) {
        if (done[(z - z0) * wide + x - x0]) continue;
        const i = z * t.width + x;
        const free = (cx: number, cz: number) => !done[(cz - z0) * wide + cx - x0] && alike(cx, cz, i);
        let [ex, ez] = [x + 1, z + 1];
        while (ex < x1 && free(ex, z)) ex++;
        const row = (cz: number) => {
          for (let cx = x; cx < ex; cx++) if (!free(cx, cz)) return false;
          return true;
        };
        while (ez < z1 && row(ez)) ez++;
        for (let cz = z; cz < ez; cz++) done.fill(1, (cz - z0) * wide + x - x0, (cz - z0) * wide + ex - x0);
        const y = this.#begin(x, z);
        const v = (px: number, pz: number) => out.vertex(px, y, pz, 0, 1, 0, 255);
        out.quad(v(x - LAP, z - LAP), v(x - LAP, ez + LAP), v(ex + LAP, ez + LAP), v(ex + LAP, z - LAP));
      }
    }
    for (const [dx, dz] of SIDES) {
      // 墙沿 x 或 z 延伸。
      const [ax, az] = [Math.abs(dz), Math.abs(dx)];
      const low = (x: number, z: number) => t.height(x + dx, z + dz);
      const starts = (x: number, z: number) => {
        const [px, pz] = [x - ax, z - az];
        if (px < x0 || pz < z0) return true;
        return !alike(px, pz, z * t.width + x) || low(px, pz) !== low(x, z);
      };
      for (let z = z0; z < z1; z++) {
        for (let x = x0; x < x1; x++) {
          const foot = low(x, z);
          if (foot >= t.ground[z * t.width + x]! || !starts(x, z)) continue;
          let n = 1;
          while (x + ax * n < x1 && z + az * n < z1 && !starts(x + ax * n, z + az * n)) n++;
          const y = this.#begin(x, z);
          const [rx, rz] = [dz, -dx];
          // 从外面看过去，左端在延伸方向的起点还是终点。
          const from = rx + rz > 0 ? 0 : n;
          const ox = x + (dx > 0 ? 1 : 0) + ax * from;
          const oz = z + (dz > 0 ? 1 : 0) + az * from;
          // 墙脚略暗，看得出高低。
          const v = (u: number, py: number, shade: number) =>
            out.vertex(ox + rx * u, py, oz + rz * u, dx, 0, dz, shade);
          const [l, r] = [-LAP, n + LAP];
          out.quad(v(l, foot, SHADE[1]), v(r, foot, SHADE[1]), v(r, y, 255), v(l, y, 255));
        }
      }
    }
  }

  /** 一列的顶面。四周都不低于它时是一个平面，否则在外露的棱上做圆角。 */
  #cap(x: number, y: number, z: number): void {
    const { terrain: t } = this;
    const out = this.#out;
    const lower = (dx: number, dz: number) => t.height(x + dx, z + dz) < y;
    const higher = (dx: number, dz: number) => t.height(x + dx, z + dz) > y;
    const shade = (sx: number, sz: number) =>
      corner(higher(sx, 0), higher(0, sz), higher(sx, sz));
    // 西北、东北、西南、东南四个角。
    const light = [shade(-1, -1), shade(1, -1), shade(-1, 1), shade(1, 1)] as const;
    const mix = (c: readonly [number, number, number, number], u: number, v: number) =>
      (c[0] * (1 - u) + c[1] * u) * (1 - v) + (c[2] * (1 - u) + c[3] * u) * v;
    const v = (u: number, w: number, drop: number, nx: number, ny: number, nz: number) =>
      out.vertex(x + u, y - drop, z + w, nx, ny, nz, mix(light, u, w));

    const open = { n: lower(0, -1), s: lower(0, 1), w: lower(-1, 0), e: lower(1, 0) };
    const notch = [lower(-1, -1), lower(1, -1), lower(-1, 1), lower(1, 1)] as const;
    if (!open.n && !open.s && !open.w && !open.e && !notch.some(Boolean)) {
      const flip = light[0] + light[3] > light[1] + light[2];
      out.quad(
        v(-LAP, -LAP, 0, 0, 1, 0),
        v(-LAP, 1 + LAP, 0, 0, 1, 0),
        v(1 + LAP, 1 + LAP, 0, 0, 1, 0),
        v(1 + LAP, -LAP, 0, 0, 1, 0),
        !flip,
      );
      return;
    }

    const r = BEVEL;
    const [a, b] = [r, 1 - r];
    const inner = [v(a, a, 0, 0, 1, 0), v(b, a, 0, 0, 1, 0), v(a, b, 0, 0, 1, 0), v(b, b, 0, 0, 1, 0)];
    out.quad(inner[0]!, inner[2]!, inner[3]!, inner[1]!);
    /** 边上的点：这一侧外露时下沉到圆角的下缘。 */
    const rim = (u: number, w: number, side: boolean, nx: number, nz: number) =>
      side ? v(u, w, r, nx, 0, nz) : v(u, w, 0, 0, 1, 0);
    const north = [rim(a, 0, open.n, 0, -1), rim(b, 0, open.n, 0, -1)] as const;
    const south = [rim(a, 1, open.s, 0, 1), rim(b, 1, open.s, 0, 1)] as const;
    const west = [rim(0, a, open.w, -1, 0), rim(0, b, open.w, -1, 0)] as const;
    const east = [rim(1, a, open.e, 1, 0), rim(1, b, open.e, 1, 0)] as const;
    out.quad(north[0], inner[0]!, inner[1]!, north[1]);
    out.quad(inner[2]!, south[0], south[1], inner[3]!);
    out.quad(west[0], west[1], inner[2]!, inner[0]!);
    out.quad(inner[1]!, inner[3]!, east[1], east[0]);

    /** 角：两侧都外露时只剩一个三角形，否则补成方形。 */
    const tip = (k: 0 | 1 | 2 | 3, alongX: number, alongZ: number, sideX: boolean, sideZ: boolean) => {
      const [sx, sz] = [k % 2 ? 1 : -1, k > 1 ? 1 : -1];
      const [u, w] = [k % 2, k > 1 ? 1 : 0];
      // 相邻两角的绕行方向相反。
      const mirrored = sx * sz < 0;
      const face = (p: number, q: number, s: number) =>
        mirrored ? out.triangle(p, s, q) : out.triangle(p, q, s);
      if (sideX && sideZ) {
        face(inner[k]!, alongZ, alongX);
        return;
      }
      const point = sideX
        ? v(u, w, r, sx, 0, 0)
        : sideZ
          ? v(u, w, r, 0, 0, sz)
          : notch[k]
            ? v(u, w, r, sx * 0.5, 0.7, sz * 0.5)
            : v(u, w, 0, 0, 1, 0);
      face(inner[k]!, alongZ, point);
      face(inner[k]!, point, alongX);
    };
    // alongX 在西或东边上，alongZ 在北或南边上。
    tip(0, west[0], north[0], open.w, open.n);
    tip(1, east[0], north[1], open.e, open.n);
    tip(2, west[1], south[0], open.w, open.s);
    tip(3, east[1], south[1], open.e, open.s);
  }

  /** 侧面的一格，以及它右边那条外露竖棱的圆角。 */
  #wall(
    x: number,
    level: number,
    z: number,
    dx: number,
    dz: number,
    below: number,
    top: number,
  ): void {
    const { terrain: t } = this;
    const out = this.#out;
    const r = BEVEL;
    const [rx, rz] = [dz, -dx];
    const height = (along: number, ahead: number) =>
      t.height(x + rx * along + dx * ahead, z + rz * along + dz * ahead);
    const openLeft = height(-1, 0) <= level;
    const right = height(1, 0);
    const openRight = right <= level;
    const y1 = level === top - 1 ? top - r : level + 1;
    // 最低一格往下多画一点，盖住相邻顶面圆角留下的豁口。
    const y0 = level === below ? level - r : level;

    const [left, ahead] = [height(-1, 1), height(1, 1)];
    const under = below > level - 1;
    const shade = {
      bl: corner(under, left > level, left > level - 1),
      br: corner(under, ahead > level, ahead > level - 1),
      tl: corner(false, left > level, left > level + 1),
      tr: corner(false, ahead > level, ahead > level + 1),
    };
    const [ox, oz] = [x + 0.5 + dx / 2 - rx / 2, z + 0.5 + dz / 2 - rz / 2];
    const v = (u: number, y: number, s: number) =>
      out.vertex(ox + rx * u, y, oz + rz * u, dx, 0, dz, s);
    const [u0, u1] = [openLeft ? r : -LAP, openRight ? 1 - r : 1 + LAP];
    const [bl, br, tr, tl] = [
      v(u0, y0, shade.bl),
      v(u1, y0, shade.br),
      v(u1, y1, shade.tr),
      v(u0, y1, shade.tl),
    ];
    out.quad(bl, br, tr, tl, shade.bl + shade.tr < shade.br + shade.tl);

    if (!openRight) return;
    // 竖棱的圆角，由它左边的那个面负责画。
    const [cx, cz] = [ox + rx, oz + rz];
    const edge = (y: number, s: number) =>
      out.vertex(cx - dx * r, y, cz - dz * r, rx, 0, rz, s);
    const base = Math.max(below, right);
    const low = level === base ? level : y0;
    const [p, q] = [v(1 - r, low, shade.br), edge(low, shade.br)];
    out.quad(p, q, edge(y1, shade.tr), v(1 - r, y1, shade.tr));
    if (level === base) {
      // 圆角让出的一小块地面。
      const up = (px: number, pz: number) => out.vertex(px, level, pz, 0, 1, 0, shade.br);
      out.triangle(up(cx, cz), up(cx - dx * r, cz - dz * r), up(cx - rx * r, cz - rz * r));
    }
  }

}

function corner(a: boolean, b: boolean, diagonal: boolean): number {
  return a && b ? SHADE[0] : SHADE[(3 - Number(a) - Number(b) - Number(diagonal)) as 0 | 1 | 2 | 3];
}
