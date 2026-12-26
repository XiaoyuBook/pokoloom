import {
  BufferGeometry,
  Color,
  ConeGeometry,
  Float32BufferAttribute,
  IcosahedronGeometry,
  Matrix4,
  Vector3,
} from "three";
import { mergeVertices } from "three/examples/jsm/utils/BufferGeometryUtils.js";
import { CROWN, DECOR, PLAIN_LEAVES } from "../world/decorShapes";
import { type Finish, blade, facets, finish, lump, tube } from "../world/sculpt";
import { type Builder, CREAM, Model, type Size, accent, fixed, main, split } from "./model";

// 草木石头。叶子随主色变化，花和果随点缀色变化。

const LEAF = fixed("#7cc04a");
const BARK = fixed("#a9774a", "plank");

/** 把布景里的草木缩放到占地大小。`over` 是树冠允许伸出占地的比例。 */
export function plant(kind: keyof typeof DECOR, style: number, size: Size, over = 1): BufferGeometry {
  return fit(DECOR[kind].build(style, PLAIN_LEAVES), size, over);
}
function fit(g: BufferGeometry, size: Size, over = 1): BufferGeometry {
  g.computeBoundingBox();
  const { min, max } = g.boundingBox!;
  const wide = Math.max(max.x, -min.x, max.z, -min.z) * 2;
  const scale = Math.min((Math.min(size.w, size.d) * over) / wide, size.h / max.y);
  return g.applyMatrix4(new Matrix4().makeScale(scale, scale, scale));
}

/** 下暗上亮的叶色，`top` 是最高处。 */
const leafy = (top: number, low = 0.56, grain = 0.8): Finish => ({
  color: (at, n) => new Color().setScalar(Math.min(1.12, low + (at.y / top) * 0.4 + n.y * 0.16)),
  tint: 1,
  tile: "leaf",
  grain,
  sway: 0.25,
});
/** 黄金角螺旋，在球面上均匀撒点。`low` 是最低到球的什么高度，-1 是底。 */
const scatter = (count: number, low = -0.6): Vector3[] =>
  Array.from({ length: count }, (_, i) => {
    const y = 0.96 - ((i + 0.5) / count) * (0.96 - low);
    const a = i * 2.39996;
    const r = Math.sqrt(1 - y * y);
    return new Vector3(Math.cos(a) * r, y, Math.sin(a) * r);
  });

/** 从中心往外长的一圈宽叶，叶尖微微下垂。 */
function rosette(m: Model, count: number, reach: number, rise: number, how: Finish, at = new Vector3(), turn = 0): Model {
  for (let i = 0; i < count; i++) {
    const a = (i / count) * Math.PI * 2 + turn;
    const [dx, dz] = [Math.cos(a), Math.sin(a)];
    const long = reach * (0.86 + (i % 3) * 0.07);
    m.add(
      blade({
        bend: (t) =>
          new Vector3(
            at.x + dx * long * t,
            at.y + rise * Math.sin(Math.min(1, t * 0.86) * Math.PI * 0.72),
            at.z + dz * long * t,
          ),
        width: (t) => reach * 0.52 * Math.sin(Math.min(1, t * 0.88 + 0.12) * Math.PI) ** 0.75 + 0.005,
        across: new Vector3(-dz, 0, dx),
        steps: 4,
        fold: 0.35,
        lift: 0.55,
      }),
      how,
    );
  }
  return m;
}
/** 五瓣小花，朝 `facing` 开。 */
function bloom(m: Model, radius: number, at: Vector3, facing: Vector3, how: Finish = accent(1.04)): Model {
  const petals = new BufferGeometry();
  const [position, index] = [[0, radius * 0.16, 0, 0, radius * -0.14, 0], [] as number[]];
  const rim = 20;
  for (let i = 0; i < rim; i++) {
    const a = (i / rim) * Math.PI * 2;
    const r = radius * (0.66 + 0.34 * Math.abs(Math.cos(a * 2.5)));
    position.push(Math.cos(a) * r, 0, Math.sin(a) * r);
    const [here, next] = [i + 2, ((i + 1) % rim) + 2];
    index.push(0, next, here, 1, here, next);
  }
  petals.setAttribute("position", new Float32BufferAttribute(position, 3));
  petals.setIndex(index);
  petals.computeVertexNormals();
  const turn = new Matrix4().lookAt(new Vector3(), facing.clone().negate(), UP).multiply(LAID);
  m.add(petals.applyMatrix4(turn).translate(at.x, at.y, at.z), how);
  const heart = at.clone().addScaledVector(facing, radius * 0.1);
  return m.ball(radius * 0.26, [heart.x, heart.y, heart.z], HEART, 1, 1);
}
const UP = new Vector3(0, 1, 0.001).normalize();
const LAID = new Matrix4().makeRotationX(Math.PI / 2);
const HEART = fixed("#ffe08a");

/** 圆树冠和一截树干，树冠上挂着果子。 */
function fruitTree(size: Size): BufferGeometry {
  const m = new Model().add(DECOR.tree.build(0, PLAIN_LEAVES));
  scatter(9, -0.5).forEach((n, i) => {
    const out = CROWN.radius * 0.97;
    const at = new Vector3(n.x * out, CROWN.at + n.y * out * CROWN.squash, n.z * out);
    m.ball(0.29, [at.x, at.y, at.z], accent(1.02), 0.96, 1);
    m.rod([at.x, at.y + 0.22, at.z], [at.x + (i % 2 ? 0.05 : -0.05), at.y + 0.4, at.z], 0.035, BARK, 5);
  });
  return fit(m.build(), size, 1.9);
}

export const PLANTS = {
  /** 一簇朝外长的六棱柱，每个面的明暗不同。 */
  crystal({ w, h, d }) {
    const m = new Model();
    const s = Math.min(w, d);
    for (const [x, z, tall, r, lean] of [
      [0, -0.04, 0.98, 0.17, 0.02], [0.2, 0.08, 0.72, 0.14, 0.26], [-0.21, 0.04, 0.78, 0.14, 0.24], [0.02, 0.24, 0.5, 0.12, 0.3],
      [0.17, -0.2, 0.56, 0.12, 0.3], [-0.17, -0.18, 0.5, 0.12, 0.32], [-0.3, 0.22, 0.3, 0.09, 0.36], [0.32, 0.24, 0.32, 0.09, 0.34],
    ] as const) {
      // 越高或越扁越直，顶端和棱肩才不会伸出占地。
      const out = (lean * Math.min(1, s / h, h / s)) / (Math.hypot(x, z) || 1);
      const axis = new Vector3(x * out, 1, z * out).normalize();
      shard(m, new Vector3(x * s, 0, z * s), axis, h * tall * axis.y, r * s);
    }
    return m.build();
  },
  /** 从顶上垂下来的冰凌。 */
  icicle({ w, h, d }) {
    const m = new Model();
    const top = lump({ radius: 1, detail: 4, bumps: 9, relief: 0.2, seed: 6 }).geometry;
    m.add(top.scale(w * 0.47, h * 0.14, d * 0.45).translate(0, h * 0.85, 0), main(1.1, "glass"));
    for (const [x, z, long, r] of [
      [-0.27, 0.1, 0.66, 0.16], [0.02, 0.02, 0.84, 0.19], [0.28, 0.08, 0.6, 0.15], [0.13, 0.28, 0.44, 0.12], [-0.13, -0.26, 0.52, 0.14], [-0.14, 0.29, 0.38, 0.11],
    ] as const) {
      const wide = r * Math.min(w, d, h * 1.5);
      const [px, pz, py] = [x * w, z * d, h * 0.88];
      const spike = [0, 0.3, 0.62, 0.86, 1].map((t) => new Vector3(px + Math.sin(t * 5 + x * 9) * wide * 0.12, py - h * long * t, pz));
      m.add(tube(spike, [wide, wide * 0.8, wide * 0.52, wide * 0.24, 0.008], 9), main(1, "glass"));
    }
    return m.build();
  },
  /** 从地里长出来的石笋。 */
  spires({ w, h, d }) {
    const m = new Model();
    const s = Math.min(w, d, h * 2);
    for (const [x, z, tall, r] of [
      [-0.12, 0, 0.97, 0.2], [0.2, 0.08, 0.7, 0.17], [0.02, 0.26, 0.42, 0.14], [0.3, -0.18, 0.44, 0.13], [-0.32, 0.18, 0.3, 0.12],
    ] as const) {
      const rings = [0, 0.16, 0.34, 0.52, 0.7, 0.86, 1];
      const path = rings.map((t, i) => new Vector3((x + Math.sin(i * 2.1 + x * 20) * 0.012) * s, h * tall * t, (z + Math.cos(i * 1.7) * 0.012) * s));
      const radii = rings.map((t, i) => s * r * (1.05 - t * 0.72) * (i % 2 ? 0.9 : 1) * (t === 1 ? 0.55 : 1));
      m.add(tube(path, radii, 11), main(0.98, "rock", 0.5));
    }
    return m.build();
  },
  /** 贴着地面微微隆起的一片：青苔和沙丘。 */
  mound({ w, h, d }, tile) {
    const { geometry, rise } = lump({ radius: 1, detail: 5, bumps: 7, relief: 0.24, seed: 4 });
    const tall = Math.min(h, 1) * (w > 1 ? 0.42 : 0.24);
    return new Model()
      .add(geometry, { color: (at) => new Color().setScalar(0.84 + rise(at) * 0.24), tint: 1, tile, grain: 0.7 })
      .build()
      .scale(w * 0.485, tall, d * 0.485);
  },
  mushroom({ w, h, d }) {
    const s = Math.min(w, h, d);
    const m = new Model();
    for (const [x, z, k] of [[-0.06, -0.04, 1], [0.29, 0.16, 0.56], [-0.27, 0.26, 0.46]] as const) {
      m.drum(0.1 * k * s, 0.13 * k * s, 0.4 * k * s, [x * s, 0, z * s], CREAM, 12);
      const [r, y] = [0.33 * k * s, 0.4 * k * s];
      m.add(lump({ radius: r, detail: 4, bumps: 1, relief: 0, seed: 3, squash: 0.74 }).geometry.translate(x * s, y + r * 0.3, z * s), {
        // 伞盖底下是浅色的菌褶。
        color: (_, n) => new Color().setScalar(n.y < -0.55 ? 1.5 : 1.04),
        tint: 1,
      });
      for (const n of scatter(8, 0.18)) {
        const spot = lump({ radius: r * (0.15 + Math.abs(n.x) * 0.07), detail: 1, bumps: 1, relief: 0, seed: 0, squash: 0.34 }).geometry;
        const turn = new Matrix4().lookAt(new Vector3(), n.clone().negate(), UP).multiply(LAID);
        spot.applyMatrix4(turn).translate(x * s + n.x * r * 0.96, y + r * 0.3 + n.y * r * 0.72, z * s + n.z * r * 0.96);
        m.add(spot, fixed("#fff4cd"));
      }
    }
    return m.build();
  },
  coral({ w, h, d }) {
    const m = new Model();
    const s = Math.min(w, d);
    for (let i = 0; i < 6; i++) {
      const a = i * 2.4;
      const [dx, dz] = [Math.cos(a) * s, Math.sin(a) * s];
      const tall = h * (0.92 - (i % 3) * 0.2);
      const bend = [0, 0.4, 0.75, 1].map((t) => new Vector3(dx * (0.06 + 0.26 * t * t), tall * t, dz * (0.06 + 0.26 * t * t)));
      m.add(tube(bend, [0.09, 0.075, 0.06, 0.045], 7), main(0.9 + (i % 3) * 0.12));
    }
    return m.build();
  },
  sprout({ w, h, d }) {
    const s = Math.min(w, h, d);
    const m = new Model()
      .add(lump({ radius: 0.24 * s, detail: 2, bumps: 5, relief: 0.1, seed: 1, squash: 0.36 }).geometry, fixed("#c08f5e"))
      .rod([0, 0, 0], [0, 0.42 * s, 0], 0.025, fixed("#8fc24d"), 6);
    for (const side of [-1, 1]) {
      const leaf = lump({ radius: 0.15 * s, detail: 2, bumps: 1, relief: 0, seed: 0, squash: 0.3 }).geometry;
      leaf.rotateZ(side * 0.5).translate(side * 0.14 * s, 0.47 * s, 0);
      m.add(leaf, { color: "#a9da5c", tint: 0.3, sway: 1 });
    }
    return m.build();
  },
  /** 贴着地面零星几丛小叶。 */
  sprigs({ w, d }) {
    const m = new Model();
    for (const [x, z, s] of [[-0.24, 0.16, 1], [0.2, 0.26, 0.8], [0.26, -0.2, 0.95], [-0.12, -0.26, 0.75]] as const) {
      rosette(m, 4, 0.17 * s, 0.1 * s, leafy(0.12, 0.8, 0.2), new Vector3(x * w, 0.01, z * d), x * 9);
    }
    return m.build();
  },
  /** 浮在水面的圆叶。 */
  pads({ w, d }) {
    const m = new Model();
    for (const [x, z, r] of [[-0.18, 0.16, 0.24], [0.24, 0.2, 0.18], [0.16, -0.18, 0.25], [-0.26, -0.24, 0.17]] as const) {
      m.drum(r, r * 0.94, 0.05, [x * w, 0, z * d], main(1, "leaf", 0.3), 16);
      m.drum(r * 0.3, r * 0.34, 0.02, [x * w, 0.05, z * d], main(1.16), 10);
    }
    return m.build();
  },
  /** 修成方块的绿篱，叶团一簇簇鼓出来。 */
  hedge({ w, h, d }) {
    const { geometry, rise } = lump({ radius: 1, detail: 9, bumps: 90, relief: 0.07, seed: 3 });
    const position = geometry.getAttribute("position");
    const at = new Vector3();
    for (let i = 0; i < position.count; i++) {
      // 把球撑成圆角的方块。
      at.fromBufferAttribute(position, i);
      const r = at.length();
      at.divideScalar(r);
      const box = (Math.abs(at.x) ** 9 + Math.abs(at.y) ** 9 + Math.abs(at.z) ** 9) ** (-1 / 9);
      at.multiplyScalar(box * r);
      position.setXYZ(i, at.x * 0.99, at.y * 0.99, at.z * 0.99);
    }
    geometry.computeVertexNormals();
    const g = finish(geometry, {
      color: (p, n) => new Color().setScalar(Math.min(1.14, 0.52 + rise(p) * 0.34 + p.y * 0.1 + n.y * 0.16)),
      tint: 1,
      tile: "leaf",
      grain: 0.9,
      sway: 0.1,
    });
    return g.scale(w / 2, h / 2, d / 2).translate(0, h / 2, 0);
  },
  /** 开满花的圆灌木。 */
  flowerBush({ w, h, d }) {
    const r = Math.min(w, h, d) * 0.47;
    const m = new Model();
    const { geometry, rise } = lump({ radius: r, detail: 5, bumps: 34, relief: 0.13, seed: 3 });
    m.add(geometry, {
      color: (at, n) => new Color().setScalar(Math.min(1.12, 0.5 + rise(at) * 0.36 + (at.y / r) * 0.12 + n.y * 0.14)),
      tint: 1,
      tile: "leaf",
      grain: 0.85,
      sway: 0.12,
    });
    geometry.translate(0, r, 0);
    for (const n of scatter(12, -0.4)) {
      bloom(m, r * 0.3, new Vector3(n.x, n.y, n.z).multiplyScalar(r * 0.94).setY(r + n.y * r * 0.94), n);
    }
    return m.build();
  },
  /** 一丛宽叶上开着几朵大花。 */
  flower({ w, h, d }) {
    const s = Math.min(w, h, d);
    const m = rosette(new Model(), 8, 0.46 * s, 0.2 * s, leafy(0.3 * s, 0.62, 0.4));
    rosette(m, 5, 0.3 * s, 0.28 * s, leafy(0.34 * s, 0.7, 0.4), new Vector3(0, 0.02, 0), 0.4);
    for (const [x, z, k] of [[0.02, -0.02, 1], [0.27, 0.12, 0.78], [-0.25, 0.17, 0.82], [0.16, -0.27, 0.86], [-0.2, -0.2, 0.92], [0.06, 0.3, 0.7]] as const) {
      const top = new Vector3(x * s, 0.44 * s * k, z * s);
      m.rod([x * s * 0.6, 0, z * s * 0.6], [top.x, top.y, top.z], 0.022 * s, { ...LEAF, sway: 0.8 }, 5);
      bloom(m, 0.155 * s, top.setY(top.y + 0.02 * s), new Vector3(x, 0.72, z + 0.2).normalize(), { ...accent(1.04), sway: 0.8 });
    }
    return m.build();
  },
  /** 三朵杯状的郁金香，宽叶抱着茎。 */
  tulip({ w, h, d }) {
    const s = Math.min(w, h, d);
    const m = rosette(new Model(), 6, 0.4 * s, 0.34 * s, leafy(0.44 * s, 0.6, 0.4));
    for (const [x, z, k] of [[0, -0.12, 1], [0.24, 0.12, 0.84], [-0.23, 0.14, 0.88]] as const) {
      const y = 0.6 * s * k;
      m.rod([x * s * 0.5, 0, z * s * 0.5], [x * s, y, z * s], 0.028 * s, { ...LEAF, sway: 0.8 }, 6);
      const cup = lump({ radius: 0.155 * s, detail: 3, bumps: 6, relief: 0.12, seed: 2, squash: 1.24 }).geometry;
      m.add(cup.translate(x * s, y + 0.12 * s, z * s), {
        color: (at) => new Color().setScalar(0.84 + ((at.y - y) / (0.3 * s)) * 0.3),
        tint: -1,
        sway: 0.8,
      });
    }
    return m.build();
  },
  /** 又宽又密的一丛尖叶，外圈平展，中间直立。 */
  tallGrass({ w, h, d }) {
    const s = Math.min(w, h, d);
    const m = new Model();
    for (const [count, out, rise, wide] of [[11, 0.47, 0.3, 0.23], [9, 0.4, 0.5, 0.21], [7, 0.27, 0.66, 0.19], [4, 0.12, 0.76, 0.16]] as const) {
      for (let i = 0; i < count; i++) {
        const a = (i / count) * Math.PI * 2 + count * 0.6;
        const [dx, dz] = [Math.cos(a), Math.sin(a)];
        const high = s * rise * (0.9 + (i % 3) * 0.05);
        const far = s * (out - 0.05);
        m.add(
          blade({
            bend: (t) => new Vector3(dx * (0.05 * s + far * t ** 1.2), high * Math.sin(t * 1.6), dz * (0.05 * s + far * t ** 1.2)),
            width: (t) => s * wide * Math.sin(Math.min(1, t * 0.8 + 0.2) * Math.PI) ** 0.85 + 0.004,
            across: new Vector3(-dz, 0, dx),
            steps: 5,
            fold: 0.45,
            lift: 0.35,
          }),
          // 根部深，叶尖亮。
          { color: (at) => new Color().setScalar(0.4 + (Math.hypot(at.x, at.z) / s) * 0.9 + (at.y / s) * 0.62), tint: 1, sway: 0.5 },
        );
      }
    }
    return m.build();
  },
  /** 番茄一类：一根藤上挂着果子。 */
  vineCrop({ w, h, d }) {
    const s = Math.min(w, h, d);
    const m = new Model().rod([0, 0, 0], [0, h * 0.9, 0], 0.035 * s, LEAF);
    [0.12, 0.42, 0.7].forEach((y, i) => {
      const at = new Vector3(0, h * y, 0);
      rosette(m, 5, s * (0.42 - i * 0.07), h * 0.13, leafy(h, 0.62, 0.3), at, i * 0.7);
    });
    for (const [a, y] of [[0.6, 0.3], [2.5, 0.42], [4.4, 0.26], [1.6, 0.62], [3.7, 0.7]] as const) {
      const [x, z] = [Math.cos(a) * s * 0.25, Math.sin(a) * s * 0.25];
      m.ball(s * 0.125, [x, h * y, z], accent(1.02), 0.92, 2);
      m.drum(0.012 * s, s * 0.05, 0.03 * s, [x, h * y + s * 0.1, z], LEAF, 5);
    }
    return m.build();
  },
  /** 马铃薯一类：叶子下面露出块茎。 */
  rootCrop({ w, h, d }) {
    const s = Math.min(w, h, d);
    const m = new Model().ball(s * 0.4, [0, s * 0.02, 0], fixed("#9a6b45", "soil", 0.6), 0.32);
    rosette(m, 6, 0.36 * s, 0.34 * s, leafy(0.6 * s, 0.6, 0.3), new Vector3(0, 0.12 * s, 0));
    rosette(m, 4, 0.22 * s, 0.4 * s, leafy(0.6 * s, 0.7, 0.3), new Vector3(0, 0.2 * s, 0), 0.5);
    for (const [x, z] of [[0.26, 0.2], [-0.22, 0.26], [0.02, 0.34]] as const) {
      m.ball(s * 0.11, [x * s, s * 0.11, z * s], accent(1.04), 0.8, 2);
    }
    return m.build();
  },
  /** 地里的一排麦穗。 */
  grain({ w, h, d }) {
    const m = new Model();
    const tall = h * 0.92;
    for (const x of split(w - 0.1, 4)) {
      for (const z of split(d - 0.2, 2)) {
        const lean = ((x * 7 + z * 3) % 1) * 0.06;
        const how = { ...main(0.86), sway: 0.9 };
        m.rod([x, 0, z], [x + lean, tall * 0.62, z], 0.018, how, 5);
        const ear = lump({ radius: 0.085, detail: 2, bumps: 12, relief: 0.2, seed: 2, squash: 2.1 }).geometry;
        m.add(ear.translate(x + lean, tall * 0.8, z), { ...main(1.1), sway: 0.9 });
      }
    }
    return m.build();
  },
  /** 藤叶中间一个大瓜。 */
  melon({ w, h, d }) {
    const r = Math.min(w, h, d) * 0.33;
    const m = rosette(new Model(), 6, r * 1.42, r * 0.5, leafy(r * 1.4, 0.6, 0.3));
    m.add(lump({ radius: r, detail: 4, bumps: 1, relief: 0, seed: 0, squash: 0.9 }).geometry.translate(0, r * 0.96, 0), {
      // 一道深一道浅的瓜皮。
      color: (at) => new Color("#4f9a45").lerp(new Color("#b5e07a"), Math.sin(Math.atan2(at.z, at.x) * 9) > 0.35 ? 1 : 0.12),
    });
    return m.rod([0, r * 1.8, 0], [r * 0.2, r * 2.06, 0], r * 0.09, LEAF).build();
  },
  /** 贴着墙垂下来的藤：两根茎，左右交错的大叶。 */
  vine({ w, h, d }) {
    const m = new Model();
    const back = -d / 2 + 0.1;
    const leaves = Math.min(28, Math.round(h * 5));
    for (const [side, x0] of [[0, -0.17], [1, 0.19]] as const) {
      const x = (y: number) => x0 * w + Math.sin(y * 4.4 + side * 2) * 0.05;
      const path = Array.from({ length: 6 }, (_, i) => new Vector3(x((i / 5) * h), 0.02 + (i / 5) * (h - 0.05), back));
      m.add(tube(path, path.map(() => 0.035), 6), { ...main(0.5), sway: 0.1 });
      for (let i = side; i < leaves; i += 2) {
        const y = h * (0.94 - (i / leaves) * 0.75) - 0.06;
        const way = (i >> 1) % 2 ? 1 : -1;
        const from = new Vector3(x(y), y, back + 0.03);
        const to = new Vector3(way * 0.17, -0.17, 0.1);
        const long = Math.min(0.34, h * 0.3);
        m.add(
          blade({
            bend: (t) => from.clone().add(new Vector3(to.x * t, to.y * t * t - 0.02 * t, to.z * Math.sin(t * 2.4))),
            // 心形：靠近叶柄处最宽。
            width: (t) => long * 1.1 * Math.min(1, 0.45 + t * 4) * Math.sin((0.3 + t * 0.7) * Math.PI) ** 0.75 + 0.004,
            across: new Vector3(-to.y, to.x, 0).normalize(),
            steps: 8,
            fold: 0.2,
            lift: 0.3,
          }),
          { color: (at) => new Color().setScalar(0.74 + ((at.z - back) / 0.14) * 0.36), tint: 1, sway: 0.25 },
        );
      }
    }
    return m.build();
  },
  /** 树桩：根部外张，断面有年轮。 */
  stump({ w, h, d }) {
    const s = Math.min(w, d);
    const r = s * 0.29;
    const tall = Math.min(h, 1) * 0.46;
    const m = new Model()
      .add(tube([0, 0.12, 0.3, 1].map((t) => new Vector3(0, tall * t, 0)), [r * 1.45, r * 1.22, r * 1.04, r], 16), BARK)
      .drum(r * 0.99, r * 1.02, 0.05, [0, tall - 0.02, 0], fixed("#96683d", "plank", 0.6), 16)
      .drum(r * 0.82, r * 0.82, 0.02, [0, tall + 0.022, 0], fixed("#e6bd82"), 16)
      .drum(r * 0.45, r * 0.45, 0.012, [0, tall + 0.038, 0], fixed("#d39f5f"), 14);
    const rootR = Math.min(r, h * 0.8);
    for (const a of [0.3, 1.75, 3.1, 4.6]) {
      const [x, z] = [Math.cos(a), Math.sin(a)];
      const root = [[0.8, 0.5, 0.42], [1.2, 0.2, 0.3], [1.62, 0.03, 0.1]] as const;
      m.add(tube(root.map(([out, y]) => new Vector3(x * r * out, tall * y, z * r * out)), root.map(([, , k]) => k * rootR), 8), BARK);
    }
    return m.build();
  },
  tree: (s) => plant("tree", 0, s, 1.9),
  fruitTree,
  fir: (size) => fit(fir().build(), size, 2),
  /** 挂满彩球的针叶树。 */
  partyTree(size) {
    const m = fir();
    scatter(22, -0.7).forEach((n, i) => {
      const y = 1.1 + (n.y + 0.7) * 1.2;
      const r = 1.18 * (1 - (y - 0.55) / 3.4);
      m.ball(0.12, [n.x * r * 1.1, y - 0.1, n.z * r * 1.1], i % 2 ? accent(1.05) : fixed("#ffd95e"), 1, 1);
    });
    m.ball(0.2, [0, 3.62, 0], fixed("#ffe07a"), 1.1, 1);
    return fit(m.build(), size, 1.5);
  },
  /** 枯树：只剩树干和几根短枝。 */
  bareTree(size) {
    const m = new Model();
    const how = main(0.96, "plank", 0.7);
    const v = (x: number, y: number, z: number) => new Vector3(x, y, z);
    m.add(tube([v(0, 0, 0), v(0.02, 0.35, 0), v(-0.03, 1.3, 0), v(0.03, 2, 0)], [0.42, 0.28, 0.24, 0.2], 9), how);
    for (const [from, to, tip, r] of [
      [v(0, 1.5, 0), v(0.42, 2.1, 0.1), v(0.6, 2.75, 0.1), 0.13],
      [v(0, 1.85, 0), v(-0.22, 2.4, -0.06), v(-0.3, 3, -0.1), 0.15],
      [v(0, 1.2, 0), v(-0.4, 1.6, 0.1), v(-0.55, 1.95, 0.16), 0.1],
    ] as const) {
      m.add(tube([from, to, tip], [r, r * 0.8, r * 0.35], 7), how);
    }
    return fit(m.build(), size, 1.3);
  },
  palm: (s) => plant("palm", 0, s, 2.2),
  bush: (s) => plant("bush", 1, s),
  grass: (s) => plant("tuft", 0, s),
  rock: (size) =>
    boulder(size, {
      color: (_, n, rise) => new Color().setScalar(0.62 + n.y * 0.14 + rise * 0.36),
      tint: 1,
    }),
  /** 顶上长着青苔的石头。 */
  mossRock: (size) =>
    boulder(size, {
      color: (at, n, rise) => {
        const mossy = n.y > 0.34 + Math.sin(at.x * 9 + at.z * 5) * 0.16;
        return new Color(mossy ? "#b3c04c" : "#a8a3a0").multiplyScalar(0.7 + rise * 0.32);
      },
    }),
} satisfies Record<string, Builder>;

/** 针叶树：一层层收上去的枝叶，每层上亮下暗，下缘参差。 */
function fir(): Model {
  const m = new Model().drum(0.17, 0.28, 0.9, [0, 0, 0], BARK, 9);
  for (const [y, r, tall] of [[0.5, 1.3, 1.2], [1.12, 1.1, 1.14], [1.74, 0.87, 1.05], [2.3, 0.62, 0.92], [2.8, 0.38, 0.84]] as const) {
    const skirt = new ConeGeometry(r, tall, 40, 4, true);
    const position = skirt.getAttribute("position");
    for (let i = 0; i < position.count; i++) {
      const [x, py, z] = [position.getX(i), position.getY(i), position.getZ(i)];
      const t = 0.5 - py / tall;
      // 下缘一长一短，像一枝枝垂下来的枝叶。
      const tooth = Math.abs(((Math.atan2(z, x) / Math.PI) * 5 + 10 + y) % 1 - 0.5) * 2;
      const wave = 1 - 0.2 * (1 - tooth) * t ** 2;
      position.setXYZ(i, x * wave, py + (1 - tooth) * 0.16 * t ** 3 - 0.06 * tooth * t ** 3, z * wave);
    }
    skirt.computeVertexNormals();
    const base = y + tall / 2;
    m.add(skirt.translate(0, base, 0), {
      color: (at, n) => new Color().setScalar(0.62 + Math.min(1, Math.max(0, (at.y - y) / tall)) * 0.42 + Math.max(0, n.y) * 0.24),
      tint: 1,
      tile: "leaf",
      grain: 0.5,
      sway: 0.35,
    });
    // 每层底面补一片暗色，从下面看不会穿。
    m.add(new ConeGeometry(r * 0.86, 0.2, 20, 1).rotateX(Math.PI).translate(0, y + 0.14, 0), { ...main(0.42), sway: 0.3 });
  }
  return m;
}

/** 从 `at` 朝 `axis` 长出的六棱柱，顶上收尖。 */
function shard(m: Model, at: Vector3, axis: Vector3, long: number, r: number): void {
  const right = new Vector3(0, 0, 1).cross(axis).normalize();
  const back = axis.clone().cross(right);
  const ring = (t: number, wide: number) =>
    Array.from({ length: 6 }, (_, k) => {
      const a = (k / 6) * Math.PI * 2 + at.x * 7;
      return at
        .clone()
        .addScaledVector(axis, long * t)
        .addScaledVector(right, Math.cos(a) * r * wide)
        .addScaledVector(back, Math.sin(a) * r * wide);
    });
  const [low, high, tip] = [ring(0, 0.82), ring(0.7, 1), at.clone().addScaledVector(axis, long)];
  low.forEach((p, k) => {
    const next = (k + 1) % 6;
    const tone = 0.86 + ((k * 5) % 6) * 0.07;
    m.add(facets([[p, low[next]!, high[next]!, high[k]!]]), main(tone, "glass", 0.7));
    m.add(facets([[high[k]!, high[next]!, tip]]), main(tone + 0.16, "glass", 0.7));
  });
}

/** 一块铺满占地的石头：被许多平面削出来的，棱上磨圆，底面埋平。 */
function boulder(
  { w, h, d }: Size,
  look: { color: (at: Vector3, normal: Vector3, rise: number) => Color; tint?: number },
): BufferGeometry {
  const cuts = [...scatter(15, -0.9)].map((n, i) => ({ n, far: 0.86 + ((i * 7) % 5) * 0.035 }));
  const raw = new IcosahedronGeometry(1, 9);
  raw.deleteAttribute("uv");
  raw.deleteAttribute("normal");
  const geometry = mergeVertices(raw, 1e-4);
  const position = geometry.getAttribute("position");
  const at = new Vector3();
  const reach = (dir: Vector3): number => {
    // 平滑地取最近的切面，棱因此是圆的。
    let sum = 0;
    for (const { n, far } of cuts) sum += Math.max(0, n.dot(dir) / far) ** 26;
    return sum ** (-1 / 26);
  };
  for (let i = 0; i < position.count; i++) {
    at.fromBufferAttribute(position, i).normalize();
    at.multiplyScalar(reach(at));
    position.setXYZ(i, at.x, at.y, at.z);
  }
  geometry.computeVertexNormals();
  geometry.computeBoundingBox();
  const { min, max } = geometry.boundingBox!;
  const wide = Math.max(max.x, -min.x, max.z, -min.z) * 2;
  const g = finish(geometry, {
    color: (p, normal) => look.color(p, normal, p.length()),
    tint: look.tint ?? 0,
    tile: "rock",
    grain: 0.45,
  });
  const floor = min.y * 0.62;
  return g.translate(0, -floor, 0).scale(w / wide, (h * 0.96) / (max.y - floor), d / wide);
}
