import { Color, ConeGeometry, Matrix4, Vector3 } from "three";
import { facets, finish, lump, mixed } from "../world/sculpt";
import {
  BRASS,
  type Builder,
  CREAM,
  DARK,
  Model,
  PANE,
  WATER,
  WOOD,
  corners,
  fixed,
  main,
  split,
} from "./model";
import { plant } from "./plants";
import { gable } from "./roofs";

// 院子里、店里的摆设，以及各种箱子和机器。

export const OUTDOORS = {
  /** 挂在墙上的薄板：招贴、相框、屏幕。 */
  panel({ w, h, d }) {
    const z = -d / 2 + 0.05;
    return new Model()
      .box([w - 0.08, h - 0.08, 0.07], [0, 0.04, z], main(0.8), 0.03)
      .box([w - 0.24, h - 0.24, 0.05], [0, 0.12, z + 0.035], main(1.12), 0.02)
      .build();
  },
  sign({ w, h }) {
    const m = new Model();
    const legs = w > 1 ? [-w / 2 + 0.24, w / 2 - 0.24] : [0];
    for (const x of legs) m.box([0.12, h * 0.6, 0.1], [x, 0, -0.03], WOOD, 0.03);
    return m
      .box([w - 0.08, h * 0.52, 0.12], [0, h * 0.45, 0.02], main(0.86, "plank"), 0.05)
      .box([w - 0.24, h * 0.52 - 0.16, 0.05], [0, h * 0.45 + 0.08, 0.075], main(1.2), 0.03)
      .build();
  },
  /** 木箱：四面有边框和一道斜撑。 */
  crate({ w, h, d }, tile) {
    const t = 0.13;
    const m = new Model().box([w - 0.12, h - 0.06, d - 0.12], [0, 0.02, 0], main(0.86, tile), 0.03);
    for (const [x, z] of corners({ w, d }, t / 2)) m.box([t, h - 0.02, t], [x, 0, z], main(1.06, tile, 0.6), 0.03);
    const reach = h - 0.02 - t * 1.5;
    for (const s of [-1, 1]) {
      for (const y of [0, h - 0.02 - t]) {
        m.box([w - t, t, t * 0.8], [0, y, s * (d / 2 - t * 0.44)], main(1, tile, 0.6), 0.03);
        m.box([t * 0.8, t, d - t], [s * (w / 2 - t * 0.44), y, 0], main(1, tile, 0.6), 0.03);
      }
      const [px, pz] = [s * (w / 2 - 0.05), s * (d / 2 - 0.05)];
      m.rod([-w / 2 + t, t, pz], [w / 2 - t, reach, pz], 0.042, main(0.98, tile, 0.4), 6);
      m.rod([px, t, -d / 2 + t], [px, reach, d / 2 - t], 0.042, main(0.98, tile, 0.4), 6);
    }
    return m.box([w - 0.1, 0.05, d - 0.1], [0, h - 0.07, 0], main(1.1, tile, 0.6), 0.02).build();
  },
  gift({ w, h, d }) {
    const [bw, bh, bd] = [w - 0.2, Math.min(h, w * 0.9) - 0.28, d - 0.2];
    const m = new Model()
      .box([bw, bh, bd], [0, 0, 0], main(1), 0.06)
      .box([bw + 0.08, 0.16, bd + 0.08], [0, bh - 0.08, 0], main(1.12), 0.05)
      .box([0.16, bh + 0.1, bd + 0.1], [0, 0, 0], CREAM, 0.03)
      .box([bw + 0.1, bh + 0.1, 0.16], [0, 0, 0], CREAM, 0.03);
    for (const s of [-1, 1]) m.ball(0.11, [s * 0.12, bh + 0.15, 0], CREAM, 0.7);
    return m.build();
  },
  barrel({ w, h, d }, tile) {
    const r = Math.min(w, d) * 0.4;
    const m = new Model()
      .drum(r, r * 0.86, h * 0.48, [0, h * 0.46, 0], main(1, tile), 16)
      .drum(r, r * 0.86, h * 0.46, [0, 0, 0], main(1, tile), 16);
    for (const y of [0.14, 0.72]) m.drum(r * 1.05, r * 1.05, 0.07, [0, h * y, 0], main(0.66, "metal", 0.6), 16);
    return m.drum(r * 0.86, r * 0.86, 0.03, [0, h * 0.94, 0], main(0.72)).build();
  },
  pot({ w, h, d }) {
    const r = Math.min(w, d) * 0.36;
    const tall = Math.min(h, 1) * 0.42;
    const greens = plant("bush", 0, { w: w * 0.9, h: h - tall + 0.12, d: d * 0.9 });
    return new Model()
      .drum(r, r * 0.7, tall, [0, 0, 0], main(1), 14)
      .drum(r * 1.12, r * 1.12, 0.09, [0, tall - 0.08, 0], main(1.12), 14)
      .add(greens.translate(0, tall - 0.12, 0))
      .build();
  },
  basin({ w, h, d }, tile) {
    const tall = Math.min(h, 1) * 0.46;
    const m = new Model();
    for (const z of [-1, 1]) m.box([w - 0.04, tall, 0.17], [0, 0, z * (d / 2 - 0.1)], main(1, tile), 0.06);
    for (const x of [-1, 1]) m.box([0.17, tall, d - 0.04], [x * (w / 2 - 0.1), 0, 0], main(1, tile), 0.06);
    m.box([w - 0.2, tall * 0.7, d - 0.2], [0, 0, 0], WATER, 0.02);
    if (h > 1) {
      m.drum(0.11, 0.17, h * 0.62, [0, 0, 0], main(0.94, tile))
        .drum(Math.min(w, d) * 0.3, 0.12, 0.16, [0, h * 0.6, 0], main(1.08, tile))
        .ball(0.16, [0, h * 0.6 + 0.24, 0], WATER, 1.2);
    }
    return m.build();
  },
  machine({ w, h, d }) {
    const m = new Model()
      .box([w - 0.1, h - 0.08, d - 0.14], [0, 0.02, -0.02], main(1, "metal", 0.5), 0.09)
      .box([w - 0.02, 0.1, d - 0.06], [0, 0, 0], main(0.7), 0.04)
      .box([w - 0.32, h * 0.36, 0.05], [0, h * 0.5, d / 2 - 0.09], fixed("#4f6b86", "glass", 0.6), 0.03);
    for (const [i, x] of [-0.16, 0, 0.16].entries()) {
      m.ball(0.045, [x, h * 0.34, d / 2 - 0.08], fixed(["#ff8a7a", "#ffd95e", "#8fdc8a"][i]!));
    }
    return m.build();
  },
  figure({ w, h, d }) {
    const tall = Math.min(h, Math.min(w, d) * 1.6);
    const r = Math.min(Math.min(w, d) * 0.3, (tall * 0.46 - 0.1) / 1.28);
    const body = tall * 0.36;
    return new Model()
      .drum(r * 1.3, r * 1.4, 0.1, [0, 0, 0], fixed("#e9dcc3"), 18)
      .ball(r, [0, 0.1 + body * 0.77, 0], main(0.95), (body * 0.8) / r)
      .ball(r * 0.86, [0, 0.1 + body * 1.5 + r * 0.3, 0], main(1.06))
      .ball(r * 0.26, [-r * 0.6, 0.1 + body * 1.5 + r * 1.02, 0], main(0.95))
      .ball(r * 0.26, [r * 0.6, 0.1 + body * 1.5 + r * 1.02, 0], main(0.95))
      .ball(r * 0.12, [-r * 0.32, 0.1 + body * 1.5 + r * 0.43, r * 0.8], DARK)
      .ball(r * 0.12, [r * 0.32, 0.1 + body * 1.5 + r * 0.43, r * 0.8], DARK)
      .build();
  },
  trophy({ w, h, d }) {
    const r = Math.min(w, d) * 0.3;
    const tall = Math.min(h, 1.2);
    return new Model()
      .box([r * 2, tall * 0.2, r * 2], [0, 0, 0], fixed("#8a6a4c", "plank", 0.5), 0.03)
      .drum(0.06, 0.12, tall * 0.24, [0, tall * 0.2, 0], main(0.94), 10)
      .drum(r, r * 0.45, tall * 0.42, [0, tall * 0.42, 0], main(1.1), 16)
      .drum(r * 1.1, r * 1.1, 0.05, [0, tall * 0.84, 0], main(1.2), 16)
      .build();
  },
  balloon({ w, h, d }) {
    const r = Math.min(w, h, d) * 0.4;
    return new Model()
      .drum(0.16, 0.2, 0.08, [0, 0, 0], main(0.7))
      .drum(0.014, 0.014, h - r * 2.2, [0, 0.05, 0], fixed("#fbf5e6"), 5)
      .ball(r, [0, h - r * 1.12, 0], main(1.1), 1.1)
      .build();
  },
  /** 人字形的帐篷，门帘往两边掀开。 */
  tent({ w, h, d }) {
    const m = new Model();
    const at = (x: number, y: number, z: number) =>
      new Vector3(x * (w / 2 - 0.06), 0.02 + y * (h - 0.16), z * (d / 2 - 0.08));
    // 两面篷布一道深一道浅。
    const stripes = 2 * Math.max(1, Math.round(d)) + 1;
    for (let i = 0; i < stripes; i++) {
      const [far, near] = [(i / stripes) * 2 - 1, ((i + 1) / stripes) * 2 - 1];
      const how = i % 2 ? CREAM : main(1.04, "weave", 0.5);
      m.add(facets([
        [at(1, 0, near), at(1, 0, far), at(0, 1, far), at(0, 1, near)],
        [at(-1, 0, far), at(-1, 0, near), at(0, 1, near), at(0, 1, far)],
      ]), how);
    }
    m.add(facets([[at(-1, 0, 1), at(1, 0, 1), at(0, 1, 1)], [at(1, 0, -1), at(-1, 0, -1), at(0, 1, -1)]]), main(0.9, "weave", 0.5));
    const front = (x: number, y: number, out: number) => at(x, y, 1).add(new Vector3(0, 0, out));
    m.add(facets([[front(-0.5, 0, 0.01), front(0.5, 0, 0.01), front(0, 0.74, 0.01)]]), fixed("#55495c"));
    for (const s of [-1, 1]) {
      const flap = [front(s * 0.5, 0, 0.012), front(s * 0.66, 0, 0.06), front(0, 0.78, 0.02), front(s * 0.26, 0.2, 0.05)];
      m.add(facets([s > 0 ? flap : [flap[0]!, flap[3]!, flap[2]!, flap[1]!]]), CREAM);
    }
    const top = h - 0.12;
    return m.rod([0, top, -d / 2 + 0.03], [0, top, d / 2 - 0.03], 0.05, WOOD, 9).build();
  },
  /** 人字顶的房子。 */
  house({ w, h, d }) {
    const wall = h * 0.52;
    const [iw, id] = [w - 0.62, d - 0.62];
    const m = new Model()
      .box([w - 0.2, 0.22, d - 0.2], [0, 0, 0], STONE, 0.06)
      .box([iw, wall, id], [0, 0.1, 0], PLASTER, 0.05)
      .add(gable({ w: w - 0.06, h, d: d - 0.04 }, wall, PLASTER));
    for (const [x, z] of corners({ w: iw + 0.08, d: id + 0.08 }, 0.08)) {
      m.box([0.2, wall + 0.06, 0.2], [x, 0.1, z], WOOD, 0.04);
    }
    const front = id / 2;
    const tall = Math.min(1.7, wall * 0.8);
    entrance(m, Math.min(1, iw * 0.34), tall, front);
    if (w > 2.4) for (const x of [-1, 1]) casement(m, x * iw * 0.31, wall * 0.42, front);
    if (h > 2.4 && w > 2.4) {
      const at = [w * 0.27, -d * 0.18] as const;
      m.box([0.5, h * 0.36, 0.5], [at[0], h * 0.6, at[1]], STONE, 0.05);
      m.box([0.62, 0.14, 0.62], [at[0], h * 0.94 - 0.14, at[1]], fixed("#cbbca3"), 0.04);
    }
    return m.build();
  },
  /** 圆顶小屋，叶子、沙子和石头都能堆成这样。 */
  hut({ w, h, d }, tile) {
    const leafy = tile === "leaf";
    const { geometry, rise } = lump({ radius: 1, detail: 7, bumps: leafy ? 70 : 9, relief: leafy ? 0.08 : 0.03, seed: 5 });
    const [rx, rz] = [w / 2 - 0.08, d / 2 - 0.12];
    const ry = Math.min(h - 0.05, Math.min(rx, rz) * 1.5);
    const m = new Model().add(finish(geometry, {
      color: (at, n) => new Color().setScalar(0.72 + rise(at) * (leafy ? 0.26 : 0.1) + n.y * 0.16 + at.y * 0.08),
      tint: 1,
      tile,
      grain: 0.8,
    }).scale(rx, ry, rz));
    const tall = Math.min(1.5, ry * 0.62);
    // 门洞伸到圆顶外面一点，边框是一圈浅色的石头。
    const z = rz * Math.sqrt(1 - Math.min(0.8, (tall / ry) ** 2)) - 0.02;
    const wide = Math.min(1.1, w * 0.4);
    m.arch(wide + 0.3, tall + 0.16, d / 2 - 0.06 - z * 0.5, [0, 0, (d / 2 - 0.06 + z * 0.5) / 2], STONE);
    m.arch(wide, tall, 0.05, [0, 0, d / 2 - 0.05], fixed("#4b4358"));
    if (w > 2.4) {
      for (const x of [-1, 1]) {
        const facing = new Vector3(x * 0.62, 0.52, 0.6).normalize();
        const inset = 0.93;
        m.ball(0.2, [facing.x * rx * inset, facing.y * ry * inset, facing.z * rz * inset], fixed("#fff3c4"), 1, 2);
      }
    }
    return m.build();
  },
  /** 平顶的厚檐建筑，正面一扇玻璃大门。 */
  pavilion({ w, h, d }) {
    const wall = h * 0.6;
    const [iw, id] = [w - 0.7, d - 0.7];
    const front = id / 2;
    const m = new Model()
      .box([w - 0.1, 0.18, d - 0.1], [0, 0, 0], STONE, 0.05)
      .box([iw, wall, id], [0, 0.1, 0], PLASTER, 0.08)
      .box([iw + 0.06, 0.3, id + 0.06], [0, 0.14, 0], main(0.94, "plain"), 0.05);
    for (const [x, z] of corners({ w: iw + 0.16, d: id + 0.16 }, 0.17)) {
      m.drum(0.17, 0.2, wall, [x, 0.12, z], fixed("#fffaf0"), 14);
    }
    const eave = Math.min(0.5, (h - wall) * 0.42);
    m.box([w - 0.04, eave, d - 0.04], [0, wall, 0], main(0.94, "plain"), 0.16)
      .box([w * 0.8, eave, d * 0.8], [0, wall + eave * 0.82, 0], main(1.06, "plain"), 0.17);
    // 最上面是扁圆的拱顶。
    const top = wall + eave * 1.7;
    const dome = lump({ radius: 1, detail: 5, bumps: 1, relief: 0, seed: 0 }).geometry;
    m.add(dome.scale(w * 0.3, h - 0.04 - top, d * 0.3).translate(0, top, 0), main(1.1, "plain"));
    const tall = Math.min(1.8, wall * 0.78);
    const wide = Math.min(1.5, iw * 0.42);
    m.arch(wide + 0.26, tall + 0.14, 0.16, [0, 0.12, front + 0.02], fixed("#fffdf6"));
    m.arch(wide, tall, 0.2, [0, 0.12, front + 0.03], PANE);
    if (w > 2.8) for (const x of [-1, 1]) casement(m, x * iw * 0.34, wall * 0.42, front);
    return m.build();
  },
  /** 凉亭：台基、四根柱子、一圈矮栏杆，正面敞开，四角攒尖的顶。 */
  gazebo({ w, h, d }, tile) {
    const eave = h * 0.62;
    const m = new Model().box([w - 0.08, 0.16, d - 0.08], [0, 0, 0], STONE, 0.05);
    const [iw, id] = [Math.min(w * 0.78, w - 0.28), Math.min(d * 0.78, d - 0.28)];
    for (const [x, z] of corners({ w: iw, d: id }, 0)) m.drum(0.1, 0.12, eave - 0.1, [x, 0.14, z], main(0.86, tile), 10);
    const rail = Math.min(0.62, eave * 0.4);
    for (const y of [rail * 0.55, rail]) {
      m.box([iw, 0.07, 0.07], [0, 0.16 + y, -id / 2], main(0.96, tile, 0.6), 0.02);
      for (const x of [-1, 1]) m.box([0.07, 0.07, id], [(x * iw) / 2, 0.16 + y, 0], main(0.96, tile, 0.6), 0.02);
    }
    m.box([w - 0.1, 0.12, d - 0.1], [0, eave, 0], main(1.06, tile, 0.6), 0.03);
    const roof = new ConeGeometry(Math.SQRT1_2, 1, 4, 1).rotateY(Math.PI / 4);
    const peak = h - 0.12 - (eave + 0.1);
    m.add(roof.scale(w - 0.02, peak, d - 0.02).translate(0, eave + 0.1 + peak / 2, 0), main(0.74, "weave", 0.4));
    return m.ball(0.1, [0, h - 0.11, 0], BRASS, 1, 2).build();
  },
  /** 铺着木板的矮台子。 */
  platform({ w, h, d }, tile) {
    const tall = Math.min(h, 1) * 0.62;
    const m = new Model().box([w - 0.12, tall - 0.08, d - 0.12], [0, 0, 0], main(0.76, tile, 0.6), 0.04);
    const boards = Math.min(24, 2 * Math.round(w));
    split(w, boards).forEach((x, i) => {
      m.box([w / boards - 0.012, 0.13, d], [x, tall - 0.13, 0], main(i % 2 ? 1 : 1.08, tile, 0.6), 0.03);
    });
    return m.build();
  },
  /** 石头围着的火堆。 */
  campfire({ w, h, d }) {
    const s = Math.min(w, d, h * 2);
    const m = new Model();
    const stones = 9;
    for (let i = 0; i < stones; i++) {
      const a = (i / stones) * Math.PI * 2;
      const r = s * (0.1 + (i % 3) * 0.012);
      m.ball(r, [Math.cos(a) * s * 0.36, r * 0.62, Math.sin(a) * s * 0.36], fixed(i % 2 ? "#a79f96" : "#bdb5aa"), 0.8, 2);
    }
    for (const a of [0.3, 1.35, 2.4]) {
      const [x, z] = [Math.cos(a) * s * 0.28, Math.sin(a) * s * 0.28];
      m.rod([x, s * 0.07, z], [-x, s * 0.2, -z], s * 0.055, fixed("#8d5b36", "plank"), 7);
    }
    // 火焰一层套一层，越往里越亮。
    for (const [r, tall, low, high] of [
      [0.24, 0.9, "#ff7a2f", "#ffb03a"],
      [0.16, 0.66, "#ffb03a", "#ffe06a"],
      [0.09, 0.42, "#ffe98f", "#fffbe0"],
    ] as const) {
      const flame = lump({ radius: 1, detail: 3, bumps: 5, relief: 0.2, seed: 4 }).geometry;
      const top = Math.min(h, s * 1.05) * tall;
      const shape = new Matrix4().makeScale(r * s, top / 2, r * s);
      const position = flame.applyMatrix4(shape).getAttribute("position");
      // 往上收成尖。
      for (let i = 0; i < position.count; i++) {
        const t = Math.max(0, position.getY(i) / (top / 2));
        position.setX(i, position.getX(i) * (1 - t * 0.85));
        position.setZ(i, position.getZ(i) * (1 - t * 0.85));
      }
      flame.computeVertexNormals();
      const tone = mixed(low, high);
      m.add(flame.translate(0, top / 2, 0), { color: (at) => tone(at.y / top), sway: 1, lit: 1 });
    }
    return m.build();
  },
  /** 撑开的大阳伞。伞面可以伸出占地。 */
  parasol({ w, h, d }) {
    const r = Math.min(w, d) * 0.92;
    const tall = h * 0.3;
    const m = new Model()
      .drum(0.035, 0.035, h - 0.06, [0, 0, 0], WOOD, 8)
      .drum(0.16, 0.22, 0.08, [0, 0, 0], CREAM)
      .ball(0.05, [0, h - 0.05, 0], CREAM);
    const slices = 8;
    for (let i = 0; i < slices; i++) {
      const cone = new ConeGeometry(r, tall, 3, 1, true, (i / slices) * Math.PI * 2, (Math.PI * 2) / slices);
      m.add(cone.translate(0, h - 0.06 - tall / 2, 0), i % 2 ? CREAM : main(1.04, "weave", 0.5));
      const under = new ConeGeometry(r, tall, 3, 1, true, (i / slices) * Math.PI * 2, (Math.PI * 2) / slices);
      m.add(under.applyMatrix4(INSIDE_OUT).translate(0, h - 0.075 - tall / 2, 0), i % 2 ? fixed("#e6dfcd") : main(0.86));
    }
    return m.build();
  },
  /** 装着土的种植槽，边沿高出土面。 */
  planter({ w, h, d }, tile) {
    const tall = Math.min(h, 1) * 0.72;
    const t = 0.15;
    const m = new Model()
      .box([w - 0.1, tall - 0.1, d - 0.1], [0, 0, 0], main(0.94, tile), 0.04)
      .box([w - 0.2, 0.05, d - 0.2], [0, tall - 0.11, 0], fixed("#7b5236", "soil"), 0.02);
    for (const s of [-1, 1]) {
      m.box([w, 0.17, t], [0, tall - 0.14, s * (d / 2 - t / 2)], main(1.08, tile, 0.5), 0.045);
      m.box([t, 0.17, d - t], [s * (w / 2 - t / 2), tall - 0.14, 0], main(1.02, tile, 0.5), 0.045);
    }
    return m.build();
  },
} satisfies Record<string, Builder>;

const STONE = fixed("#d8cbb4", "stone", 0.7);
const PLASTER = fixed("#fbf0d9", "plain", 0.6);

/** 正面的拱门：木门板、浅色门框和一级台阶。 */
function entrance(m: Model, wide: number, tall: number, z: number): void {
  m.arch(wide + 0.24, tall + 0.12, 0.14, [0, 0.12, z + 0.03], fixed("#fffaf0"))
    .arch(wide, tall, 0.2, [0, 0.12, z + 0.03], fixed("#b57f4e", "plank", 0.8))
    .ball(0.06, [wide * 0.3, 0.12 + tall * 0.46, z + 0.15], BRASS, 1, 1)
    .box([wide + 0.36, 0.12, 0.26], [0, 0, z + 0.16], fixed("#cbbca3", "stone", 0.5), 0.04);
}
/** 浅色窗框的方窗，`y` 是窗台的高度。 */
function casement(m: Model, x: number, y: number, z: number): void {
  m.box([0.72, 0.72, 0.12], [x, y, z + 0.02], fixed("#fffaf0"), 0.035)
    .box([0.54, 0.54, 0.16], [x, y + 0.09, z + 0.02], { ...PANE, color: "#8fd3ea" }, 0.02)
    .box([0.05, 0.56, 0.2], [x, y + 0.08, z + 0.01], fixed("#fffaf0"), 0.01)
    .box([0.56, 0.05, 0.2], [x, y + 0.335, z + 0.01], fixed("#fffaf0"), 0.01)
    .box([0.82, 0.08, 0.2], [x, y - 0.04, z + 0.04], WOOD, 0.02);
}

/** 镜像后面朝里，伞从下面看也是实的。 */
const INSIDE_OUT = new Matrix4().makeScale(-1, 1, 1);
