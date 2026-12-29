import { BoxGeometry, type BufferGeometry, Vector3 } from "three";
import { tube } from "../world/sculpt";
import type { Tile } from "../world/tiles";
import {
  type Builder,
  BRASS,
  DARK,
  GLASS,
  GLOW,
  Model,
  PANE,
  type Size,
  WOOD,
  along,
  cells,
  corners,
  fixed,
  isSimpleBoxes,
  main,
  split,
} from "./model";

// 盖房子用的：方块、门窗、柱子和围栏。屋顶在 roofs.ts。

const pillar = ({ w, h, d }: Size, tile: Tile, foot: boolean, head: boolean): BufferGeometry => {
  const r = Math.min(w, d) * 0.34;
  const m = new Model().drum(r, r, h, [0, 0, 0], main(1, tile), 18);
  if (foot) {
    m.drum(r * 1.3, r * 1.36, 0.12, [0, 0, 0], main(0.88, tile), 18)
      .drum(r * 1.1, r * 1.24, 0.1, [0, 0.12, 0], main(1.04, tile), 18);
  }
  if (head) {
    m.drum(r * 1.36, r * 1.3, 0.12, [0, h - 0.12, 0], main(1.08, tile), 18)
      .drum(r * 1.24, r * 1.1, 0.1, [0, h - 0.22, 0], main(0.94, tile), 18);
  }
  return m.build();
};

/** 前后走向，两端有法兰，看进去是黑的。铁管细一些，从一格的正中穿过。 */
function pipe({ w, h, d }: Size, tile: Tile): Model {
  const thin = tile === "metal";
  const r = Math.min(w, h) * (thin ? 0.22 : 0.38);
  const y = thin ? h / 2 : Math.min(h / 2, r * 1.25);
  const how = (tone: number) => main(tone, "metal", 0.35);
  const m = new Model().rod([0, y, -d / 2 + 0.02], [0, y, d / 2 - 0.02], r, how(1), 20);
  for (const z of [-1, 1]) {
    const [near, far] = [z * (d / 2 - 0.004), z * (d / 2 - 0.16)];
    m.rod([0, y, Math.min(near, far)], [0, y, Math.max(near, far)], r * 1.18, how(0.88), 20);
    m.rod([0, y, (z * d) / 2 - z * 0.02], [0, y, (z * d) / 2], r * 0.82, DARK, 20);
  }
  return m;
}

function curb({ w, h, d }: Size, tile: Tile, lit: boolean, form: "straight" | "stub" | "corner"): BufferGeometry {
  const tall = Math.min(h, 1) * 0.36;
  const wide = d * 0.5;
  const m = new Model();
  // 每一段是 [长, 宽, 中心]，拐角由两段拼成。
  const spans: readonly (readonly [number, number, number, number])[] =
    form === "straight" ? [[w, wide, 0, 0]]
    : form === "stub" ? [[w * 0.5, wide, 0, 0]]
    : [[w * 0.75, wide, w * 0.125, 0], [w * 0.5, d * 0.75, 0, d * 0.125]];
  for (const [sx, sz, x, z] of spans) m.box([sx, tall, sz], [x, 0, z], main(1, tile), 0.07);
  if (!lit) return m.build();
  const lights: readonly (readonly [number, number])[] =
    form === "straight" ? [[-w / 4, 0], [w / 4, 0]] : form === "stub" ? [[0, 0]] : [[0, 0], [w / 4, 0], [0, d / 4]];
  for (const [x, z] of lights) m.box([w / 4 + 0.13, 0.02, d / 4 + 0.13], [x, tall - 0.004, z], GLOW, 0.01);
  return m.build();
}

export const BUILDING = {
  block: ({ w, h, d }, tile) =>
    new Model().box([w, h, d], [0, 0, 0], { ...main(1, tile), skinned: true }, 0.075).build(),
  /** 草皮盖在土上，边缘略微垂下。 */
  turf: ({ w, h, d }) =>
    isSimpleBoxes()
      ? new Model()
          .add(
            new BoxGeometry(w - 0.05, h - 0.12, d - 0.05).translate(0, (h - 0.12) / 2, 0),
            fixed("#dfb27e", "soil"),
          )
          .add(new BoxGeometry(w, 0.32, d).translate(0, h - 0.16, 0), main(1, "turf"))
          .build()
      : new Model()
          .box([w - 0.05, h - 0.12, d - 0.05], [0, 0, 0], fixed("#dfb27e", "soil"), 0.06)
          .box([w, 0.32, d], [0, h - 0.32, 0], main(1, "turf"), 0.085)
          .build(),
  mat: ({ w, d }, tile) =>
    new Model()
      .box([w - 0.06, 0.07, d - 0.06], [0, 0, 0], main(0.84, tile), 0.03)
      .box([w - 0.26, 0.04, d - 0.26], [0, 0.05, 0], main(1.12, tile), 0.02)
      .build(),
  /** 圆形和椭圆形的垫子。 */
  roundMat({ w, d }, tile) {
    const g = new Model()
      .drum(0.47, 0.485, 0.06, [0, 0, 0], main(0.84, tile), 32)
      .drum(0.4, 0.4, 0.03, [0, 0.055, 0], main(1.1, tile), 32)
      .build();
    return g.scale(w, 1, d);
  },
  /** 几块散放的石板。 */
  stones: ({ w, d }) => {
    const m = new Model();
    for (const [x, z, r, wide] of [[-0.2, -0.2, 0.2, 1.3], [0.24, -0.16, 0.19, 1.2], [0.02, 0.24, 0.21, 1.6]] as const) {
      m.drum(r, r * 1.08, 0.08, [0, 0, 0], main(x > 0 ? 1.06 : 0.96, "rock", 0.5), 11);
      const stone = m.last();
      stone.scale(wide * w, 1, d).translate(x * w, 0, z * d);
    }
    return m.build();
  },
  /** 几条横铺的木板，之间留缝。 */
  planks({ w, d }, tile) {
    const m = new Model();
    split(d, 3).forEach((z, i) => {
      m.box([w - 0.1 - (i % 2) * 0.08, 0.09, d / 3 - 0.07], [(i % 2 ? 1 : -1) * 0.02, 0, z], main(i % 2 ? 0.94 : 1.06, tile), 0.04);
    });
    return m.build();
  },
  /** 四根杆子撑着的台面或篷布。 */
  canopy({ w, h, d }, tile) {
    const tall = Math.min(h, 1) * 0.88;
    const m = new Model().box([w - 0.02, 0.1, d - 0.02], [0, tall, 0], main(1.05, tile, 0.6), 0.035);
    for (const [x, z] of corners({ w, d }, 0.09)) m.box([0.11, tall, 0.11], [x, 0, z], main(0.82, tile, 0.6), 0.03);
    for (const z of [-1, 1]) {
      m.rod([-w / 2 + 0.1, 0.12, z * (d / 2 - 0.09)], [w / 2 - 0.1, tall - 0.08, z * (d / 2 - 0.09)], 0.03, main(0.7));
    }
    return m.build();
  },
  /** 每格四级。 */
  stairs({ w, h, d }, tile) {
    const m = new Model();
    const steps = 4 * Math.min(6, Math.max(1, Math.round(h)));
    for (let i = 0; i < steps; i++) {
      const depth = d * (1 - i / steps);
      m.box([w, h / steps, depth], [0, (i * h) / steps, (depth - d) / 2], main(i % 2 ? 0.94 : 1.04, tile, 0.7), 0.035);
    }
    return m.build();
  },
  ladder({ w, h, d }, tile) {
    const z = -d / 2 + 0.12;
    const m = new Model();
    for (const x of [-1, 1]) m.box([0.11, h, 0.11], [x * (w * 0.32), 0, z], main(0.9, tile), 0.03);
    const rungs = Math.min(48, Math.round(h * 4));
    for (let i = 0; i < rungs; i++) {
      m.box([w * 0.62, 0.08, 0.08], [0, ((i + 0.5) / rungs) * h - 0.04, z], main(1.06, tile), 0.03);
    }
    return m.build();
  },
  door({ w, h }, tile) {
    const m = new Model()
      .box([w, 0.1, 0.24], [0, h - 0.1, 0], main(0.8, tile), 0.03)
      .box([0.1, h, 0.24], [-w / 2 + 0.05, 0, 0], main(0.8, tile), 0.03)
      .box([0.1, h, 0.24], [w / 2 - 0.05, 0, 0], main(0.8, tile), 0.03);
    const leaves = Math.max(1, Math.min(4, Math.round(w)));
    const width = (w - 0.2) / leaves;
    for (let i = 0; i < leaves; i++) {
      const x = -w / 2 + 0.1 + width * (i + 0.5);
      m.box([width - 0.02, h - 0.12, 0.1], [x, 0.02, 0], main(1.04, tile), 0.03);
      for (const y of [0.12, 0.56]) {
        m.box([width - 0.26, (h - 0.12) * 0.32, 0.13], [x, 0.02 + (h - 0.12) * y, 0], main(1.18, tile), 0.03);
      }
      const knob = x + (i % 2 ? -1 : 1) * (width / 2 - 0.09);
      for (const z of [-0.09, 0.09]) m.ball(0.05, [knob, h * 0.48, z], BRASS);
    }
    return m.build();
  },
  /** 齐腰高的两扇栅门。 */
  gate({ w, h }, tile) {
    const m = new Model();
    const tall = Math.min(h, 1);
    const pales = 2 * Math.max(2, Math.round(w * 2));
    const wide = (w - 0.06) / pales;
    split(w - 0.06, pales).forEach((x) => {
      // 每扇靠中间的一侧高，连起来是一道拱。
      const crown = Math.cos((x / w) * Math.PI) * 0.2;
      m.box([wide - 0.035, tall * (0.64 + crown), 0.13], [x, 0.04, 0], main(x > 0 ? 1.04 : 0.98, tile, 0.6), 0.045);
    });
    for (const y of [0.18, 0.5]) {
      for (const x of [-1, 1]) m.box([w / 2 - 0.08, 0.1, 0.07], [(x * w) / 4, tall * y, -0.08], main(0.82, tile), 0.025);
    }
    return m.build();
  },
  /** 一片片横着的卷帘。 */
  shutter({ w, h }) {
    const m = new Model().box([w, 0.2, 0.36], [0, h - 0.2, 0], main(0.78, "metal", 0.4), 0.05);
    for (const x of [-1, 1]) m.box([0.12, h - 0.1, 0.26], [x * (w / 2 - 0.06), 0, 0], main(0.82, "metal", 0.4), 0.03);
    const slats = Math.min(40, Math.round(h * 5));
    split(h - 0.2, slats).forEach((y, i) => {
      const tall = (h - 0.2) / slats;
      m.box([w - 0.2, tall - 0.012, 0.1], [0, (h - 0.2) / 2 + y - tall / 2, 0], main(i % 2 ? 1 : 1.06, "plain"), 0.03);
    });
    return m.build();
  },
  /** 厚框里嵌一整块玻璃，大窗加一道窗棂。 */
  window({ w, h }, tile) {
    const m = new Model().box([w - 0.1, h - 0.1, 0.06], [0, 0.05, 0], PANE, 0.02);
    const t = 0.15;
    for (const y of [0, h - t]) m.box([w, t, 0.24], [0, y, 0], main(1.02, tile, 0.6), 0.05);
    for (const x of [-1, 1]) m.box([t, h - 0.04, 0.24], [x * (w / 2 - t / 2), 0.02, 0], main(0.96, tile, 0.6), 0.05);
    for (const x of cells(w).slice(1)) m.box([0.08, h - 0.1, 0.14], [x - w / cells(w).length / 2, 0.05, 0], main(1.04, tile, 0.6), 0.03);
    if (h > 1.5) m.box([w - 0.1, 0.08, 0.14], [0, h / 2 - 0.04, 0], main(1.04, tile, 0.6), 0.03);
    return m.build();
  },
  /** 一整块玻璃。 */
  pane: ({ w, h }) =>
    new Model()
      .box([w, h, 0.09], [0, 0, 0], { ...GLASS, tint: 0.5 }, 0.03)
      .box([w - 0.16, h - 0.16, 0.1], [0, 0.08, 0], { ...GLASS, tint: 0.25 }, 0.02)
      .build(),
  /** 挂在横杆上的帘子，竖着打褶。 */
  curtain({ w, h, d }) {
    const z = -d / 2 + 0.16;
    const m = new Model().rod([-w / 2 + 0.02, h - 0.07, z], [w / 2 - 0.02, h - 0.07, z], 0.035, fixed("#c9a27c", "plank"));
    const folds = Math.min(40, Math.max(4, Math.round(w * 6)));
    split(w - 0.1, folds).forEach((x, i) => {
      const r = ((w - 0.1) / folds) * 0.62;
      m.drum(r * 0.86, r, h - 0.14, [x, 0.04, z + (i % 2 ? 0.035 : -0.015)], main(i % 2 ? 1.04 : 0.92, "weave", 0.4), 7);
    });
    return m.build();
  },
  /** 两根粗柱，中间一道横档。 */
  fence({ w, h, d }, tile) {
    const m = new Model();
    const tall = Math.min(h, 1);
    const thick = 0.23;
    for (const x of along(w, thick / 2 + 0.01)) {
      m.box([thick, tall * 0.92, Math.min(0.3, d)], [x, 0, 0], main(0.95, tile, 0.7), 0.05);
    }
    return m.box([w - 0.1, tall * 0.2, 0.15], [0, tall * 0.4, 0], main(1.06, tile, 0.7), 0.045).build();
  },
  /** 圆拱形的栏杆，中间几根辐条。 */
  hoop({ w, h }) {
    const m = new Model();
    const [r, tall] = [0.075, Math.min(h, 1) * 0.7];
    const half = w / 2 - r - 0.02;
    const bend = Math.min(half, tall * 0.42);
    const path = [new Vector3(-half, 0, 0)];
    for (let i = 0; i <= 8; i++) {
      const a = Math.PI - (i / 8) * (Math.PI / 2);
      path.push(new Vector3(-half + bend + Math.cos(a) * bend, tall - bend + Math.sin(a) * bend, 0));
    }
    const right = path.toReversed().map((p) => new Vector3(-p.x, p.y, p.z));
    const arc = [...path, ...right.filter((p) => p.x > 1e-6 || path.at(-1)!.x < -1e-6)];
    m.add(tube(arc, arc.map(() => r), 9), main(1));
    m.rod([-half, 0.16, 0], [half, 0.16, 0], 0.055, main(0.94), 8);
    for (const x of along(w, 0.3)) {
      const edge = Math.max(0, Math.abs(x) - (half - bend));
      m.rod([x * 0.3, 0.16, 0], [x, tall - bend + Math.sqrt(Math.max(0, bend ** 2 - edge ** 2)) - 0.04, 0], 0.035, main(0.97));
    }
    return m.build();
  },
  /** 一排竖着的木板。 */
  boards({ w, h }, tile) {
    const m = new Model();
    const count = Math.min(60, Math.max(3, Math.round(w * 4)));
    split(w, count).forEach((x, i) => {
      m.box([w / count - 0.03, h - (i % 2) * 0.05, 0.16], [x, 0, 0], main(i % 2 ? 0.94 : 1.05, tile), 0.04);
    });
    return m.build();
  },
  /** 整片的隔板。 */
  partition: ({ w, h }) => new Model().box([w, h, 0.3], [0, 0, 0], main(1, "plain"), 0.04).build(),
  pillar: (size, tile) => pillar(size, tile, true, true),
  /** 一整根柱子分成的上、中、下三段。 */
  pillarHead: (size, tile) => pillar(size, tile, false, true),
  pillarShaft: (size, tile) => pillar(size, tile, false, false),
  pillarFoot: (size, tile) => pillar(size, tile, true, false),
  /** 方柱。 */
  post: ({ w, h, d }, tile) =>
    new Model().box([w * 0.36, h, d * 0.36], [0, 0, 0], main(1, tile), 0.05).build(),
  /** 横着的方梁，左右走向。 */
  beam: ({ w, h, d }, tile) =>
    new Model().box([w, Math.min(h, 1) * 0.36, d * 0.36], [0, 0, 0], main(1, tile), 0.05).build(),
  /** 立着的圆木，看得见年轮。 */
  roundPost({ w, h, d }, tile) {
    const r = Math.min(w, d) * 0.46;
    return new Model()
      .drum(r, r, h - 0.03, [0, 0, 0], main(0.94, tile), 18)
      .drum(r * 0.84, r * 0.84, 0.03, [0, h - 0.03, 0], main(1.25), 18)
      .build();
  },
  /** 左右走向的圆木，两端看得见年轮。 */
  log({ w, h, d }, tile) {
    const r = Math.min(h, d) * 0.47;
    return new Model()
      .rod([-w / 2 + 0.02, r, 0], [w / 2 - 0.02, r, 0], r, main(0.96, tile), 18)
      .rod([-w / 2, r, 0], [w / 2, r, 0], r * 0.82, main(1.28), 18)
      .build();
  },
  /** 前后走向的粗管子。 */
  pipe: (size, tile) => pipe(size, tile).build(),
  pipeUp({ w, h, d }, tile) {
    const g = pipe({ w, h: d, d: h }, tile).build();
    return g.translate(0, -d / 2, 0).rotateX(-Math.PI / 2).translate(0, h / 2, 0);
  },
  /** 垂下来的绳索和链条。 */
  rope: ({ h }) => new Model().drum(0.05, 0.05, h, [0, 0, 0], main(1, "straw"), 8).build(),
  /** 贴着地面的一条路缘，带灯的那几种顶上发亮。 */
  curb: (size, tile) => curb(size, tile, false, "straight"),
  curbStub: (size, tile) => curb(size, tile, false, "stub"),
  curbCorner: (size, tile) => curb(size, tile, false, "corner"),
  litCurb: (size, tile) => curb(size, tile, true, "straight"),
  litCurbStub: (size, tile) => curb(size, tile, true, "stub"),
  litCurbCorner: (size, tile) => curb(size, tile, true, "corner"),
  /** 枕木上架着两根铁轨，前后走向。 */
  rail({ w, d }) {
    const m = new Model();
    const ties = 3 * Math.min(8, Math.max(1, Math.round(d)));
    for (const z of split(d, ties)) m.box([w * 0.92, 0.09, (d / ties) * 0.56], [0, 0, z], WOOD, 0.03);
    for (const x of [-1, 1]) m.box([0.1, 0.12, d], [x * w * 0.27, 0.07, 0], main(1, "metal", 0.4), 0.03);
    return m.build();
  },
  /** 一根柱子撑着的桥面。 */
  pier({ w, h, d }, tile) {
    const m = new Model().box([0.24, h - 0.12, 0.24], [0, 0, 0], main(0.8, tile), 0.05);
    m.box([w * 0.7, 0.14, 0.18], [0, h - 0.28, 0], main(0.86, tile), 0.04);
    split(d, 3).forEach((z, i) => m.box([w, 0.14, d / 3 - 0.02], [0, h - 0.14, z], main(i % 2 ? 0.96 : 1.06, tile), 0.04));
    return m.build();
  },
  /** 只有十二条棱的框。 */
  cage({ w, h, d }) {
    const [t, m] = [0.11, new Model()];
    for (const x of [-1, 1]) {
      for (const z of [-1, 1]) m.box([t, h, t], [(x * (w - t)) / 2, 0, (z * (d - t)) / 2], main(1), 0.02);
      for (const y of [0, h - t]) m.box([t, t, d], [(x * (w - t)) / 2, y, 0], main(0.94), 0.02);
    }
    for (const z of [-1, 1]) for (const y of [0, h - t]) m.box([w, t, t], [0, y, (z * (d - t)) / 2], main(0.94), 0.02);
    return m.build();
  },
} satisfies Record<string, Builder>;
