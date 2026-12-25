import { Vector3 } from "three";
import { blade } from "../world/sculpt";
import {
  BRASS,
  type Builder,
  CREAM,
  GLOW,
  Model,
  PALE,
  WOOD,
  cells,
  corners,
  fixed,
  main,
  split,
} from "./model";

// 桌椅床柜和灯。

const BOOKS = ["#e58a78", "#f0c465", "#8dc487", "#7fb4dd", "#b79bd8", "#f2ead6"] as const;

export const FURNITURE = {
  /** 桌面厚、桌腿粗而短。 */
  table(s, tile) {
    const { w, h, d } = s;
    const top = Math.min(h, 1) * 0.58;
    const m = new Model();
    const boards = Math.max(2, Math.round(w * 2));
    const wide = (w - 0.06) / boards;
    split(w - 0.06, boards).forEach((x, i) => {
      m.box([wide - 0.008, 0.16, d - 0.08], [x, top - 0.16, 0], main(i % 2 ? 1.02 : 1.09, tile, 0.6), 0.045);
    });
    for (const [x, z] of corners(s, 0.2)) m.box([0.2, top - 0.14, 0.2], [x, 0, z], main(0.8, tile, 0.6), 0.04);
    return m.build();
  },
  /** 柜台：深色台面，浅色柜身。 */
  counter({ w, h, d }, tile) {
    const tall = Math.min(h, 1) * 0.84;
    const m = new Model()
      .box([w - 0.12, tall - 0.16, d - 0.18], [0, 0.04, 0], PALE, 0.04)
      .box([w - 0.16, 0.08, d - 0.22], [0, 0, 0], main(0.6, tile), 0.02)
      .box([w, 0.17, d - 0.02], [0, tall - 0.17, 0], main(1.04, tile, 0.6), 0.055);
    for (const x of cells(w)) {
      const wide = w / cells(w).length - 0.24;
      m.box([wide, tall - 0.42, 0.04], [x, 0.14, d / 2 - 0.09], { ...PALE, color: "#fffaf0" }, 0.02);
    }
    return m.build();
  },
  /** 圆桌：厚厚的桌面，中间一根粗腿。 */
  roundTable({ w, h, d }, tile) {
    const r = Math.min(w, d) / 2 - 0.02;
    const top = Math.min(h, 1) * 0.58;
    return new Model()
      .drum(r * 0.96, r * 0.92, 0.18, [0, top - 0.2, 0], main(0.98, tile, 0.6), 28)
      .drum(r * 0.9, r * 0.96, 0.03, [0, top - 0.02, 0], main(1.12, tile, 0.6), 28)
      .drum(r * 0.46, r * 0.54, top - 0.18, [0, 0, 0], main(0.72, tile, 0.6), 18)
      .build();
  },
  chair(s, tile) {
    const { w, h, d } = s;
    const m = new Model().box([w - 0.18, 0.16, d - 0.2], [0, 0.26, 0.02], main(1.08, tile, 0.6), 0.06);
    for (const [x, z] of corners({ w, d: d - 0.04 }, 0.19)) {
      m.box([0.15, 0.3, 0.15], [x, 0, z], main(0.78, tile, 0.6), 0.035);
    }
    return m
      .box([w - 0.2, Math.min(h, 1.2) * 0.6, 0.15], [0, 0.34, -d / 2 + 0.2], main(0.97, tile, 0.6), 0.065)
      .box([w - 0.42, Math.min(h, 1.2) * 0.34, 0.04], [0, 0.5, -d / 2 + 0.285], main(1.14, tile, 0.4), 0.02)
      .build();
  },
  /** 矮圆凳：一块软垫和四条短腿。 */
  stool({ w, d }, tile) {
    const m = new Model();
    for (const [x, z] of corners({ w, d }, 0.29)) m.drum(0.075, 0.065, 0.2, [x, 0, z], main(0.68, tile, 0.6), 9);
    return m
      .drum(0.38, 0.4, 0.16, [0, 0.16, 0], main(0.98, tile, 0.6), 24)
      .drum(0.3, 0.38, 0.06, [0, 0.32, 0], main(1.1, tile, 0.6), 24)
      .build();
  },
  /** 直接放在地上的软垫。 */
  cushion: ({ w, d }) =>
    new Model()
      .box([w - 0.14, 0.26, d - 0.14], [0, 0, 0], main(1, "weave", 0.5), 0.125)
      .box([w - 0.44, 0.03, d - 0.44], [0, 0.245, 0], main(1.1, "weave", 0.5), 0.014)
      .ball(0.05, [0, 0.27, 0], main(0.8), 0.5, 1)
      .build(),
  /** 没有靠背的长凳。 */
  bench(s, tile) {
    const { w, d } = s;
    const m = new Model();
    for (const [i, z] of [-0.17, 0.17].entries()) {
      m.box([w - 0.04, 0.14, 0.32], [0, 0.26, z], main(i ? 1.08 : 1, tile, 0.7), 0.045);
    }
    for (const x of [-1, 1]) m.box([0.18, 0.28, d - 0.42], [x * (w / 2 - 0.26), 0, 0], main(0.76, tile, 0.6), 0.04);
    return m.build();
  },
  /** 有靠背的公园长椅。 */
  settee(s, tile) {
    const { w, d } = s;
    const m = new Model();
    for (const z of [-0.16, 0.14]) m.box([w - 0.06, 0.1, 0.27], [0, 0.32, z], main(1.06, tile, 0.7), 0.04);
    for (const x of [-1, 1]) {
      m.box([0.14, 0.34, d - 0.36], [x * (w / 2 - 0.2), 0, 0], main(0.72, tile, 0.6), 0.03);
      m.box([0.12, 0.52, 0.12], [x * (w / 2 - 0.2), 0.34, -d / 2 + 0.17], main(0.72, tile, 0.6), 0.03);
    }
    return m.box([w - 0.06, 0.24, 0.09], [0, 0.56, -d / 2 + 0.2], main(1, tile, 0.7), 0.04).build();
  },
  /** 靠背放倒的躺椅，头朝后。 */
  lounger({ w, d }) {
    const profile = [[d / 2 - 0.08, 0.3], [0.12, 0.34], [-d * 0.12, 0.42], [-d / 2 + 0.14, 0.9]] as const;
    const m = new Model();
    const at = (t: number) => {
      const f = Math.min(0.9999, t) * (profile.length - 1);
      const [a, b] = [profile[Math.floor(f)]!, profile[Math.floor(f) + 1]!];
      const k = f % 1;
      return new Vector3(0, a[1] + (b[1] - a[1]) * k, a[0] + (b[0] - a[0]) * k);
    };
    const stripes = 5;
    for (let i = 0; i < stripes; i++) {
      const x = ((i + 0.5) / stripes - 0.5) * (w - 0.24);
      const cloth = blade({
        bend: (t) => at(t).setX(x),
        width: () => (w - 0.24) / stripes,
        across: new Vector3(1, 0, 0),
        steps: 6,
        lift: 0.4,
      });
      m.add(cloth, i % 2 ? CREAM : main(1.05, "weave", 0.6));
    }
    for (const side of [-1, 1]) {
      const x = side * (w / 2 - 0.1);
      profile.slice(1).forEach((b, i) => {
        const a = profile[i]!;
        m.rod([x, a[1] - 0.03, a[0]], [x, b[1] - 0.03, b[0]], 0.035, WOOD);
      });
      m.rod([x, 0.02, d / 2 - 0.3], [x, 0.36, d / 2 - 0.12], 0.035, WOOD);
      m.rod([x, 0.02, -d / 2 + 0.2], [x, 0.5, -d * 0.02], 0.035, WOOD);
    }
    return m.build();
  },
  sofa({ w, d }, tile) {
    const m = new Model()
      .box([w - 0.08, 0.32, d - 0.12], [0, 0.06, 0], main(0.9, tile), 0.08)
      .box([w - 0.08, 0.78, 0.26], [0, 0.08, -d / 2 + 0.2], main(0.98, tile), 0.11);
    for (const x of [-1, 1]) {
      m.box([0.2, 0.52, d - 0.14], [x * (w / 2 - 0.14), 0.06, 0], main(0.94, tile), 0.09);
    }
    for (const x of cells(w - 0.44)) {
      m.box([(w - 0.44) / cells(w - 0.44).length - 0.03, 0.17, d - 0.42], [x, 0.34, 0.08], main(1.14, tile), 0.07);
    }
    return m.build();
  },
  bed({ w, d }, tile) {
    const frame = tile === "metal" ? fixed("#57525f", "metal", 0.4) : WOOD;
    const m = new Model()
      .box([w - 0.06, 0.24, d - 0.06], [0, 0.06, 0], frame, 0.06)
      .box([w - 0.04, 0.66, 0.16], [0, 0, -d / 2 + 0.1], frame, 0.065)
      .box([w - 0.04, 0.38, 0.14], [0, 0, d / 2 - 0.09], frame, 0.055)
      .box([w - 0.16, 0.2, d - 0.32], [0, 0.24, 0.01], CREAM, 0.08)
      .box([w - 0.1, 0.17, (d - 0.3) * 0.62], [0, 0.32, d * 0.15], main(1.02, "weave", 0.6), 0.08)
      .box([w - 0.1, 0.06, 0.18], [0, 0.45, d * 0.15 - (d - 0.3) * 0.25], CREAM, 0.028);
    const pillows = Math.max(1, Math.round(w / 1.4));
    for (let i = 0; i < pillows; i++) {
      const x = ((i + 0.5) / pillows - 0.5) * (w - 0.2);
      m.box([Math.min(0.72, w - 0.4), 0.17, 0.34], [x, 0.4, -d / 2 + 0.42], fixed("#ffffff"), 0.08);
    }
    return m.build();
  },
  /** 睡袋和被子：贴着地面，一头有枕头。 */
  bedroll({ w, d }) {
    return new Model()
      .box([w - 0.14, 0.2, d - 0.08], [0, 0, 0], main(0.96, "weave", 0.6), 0.09)
      .box([w - 0.1, 0.12, (d - 0.1) * 0.62], [0, 0.13, d * 0.17], main(1.08, "weave", 0.6), 0.055)
      .box([w - 0.12, 0.07, 0.16], [0, 0.2, -d * 0.1], CREAM, 0.03)
      .box([Math.min(0.66, w - 0.3), 0.14, 0.34], [0, 0.17, -d / 2 + 0.3], fixed("#fffdf6"), 0.065)
      .build();
  },
  cabinet({ w, h, d }, tile) {
    const m = new Model()
      .box([w - 0.1, 0.1, d - 0.18], [0, 0, 0], main(0.62, tile, 0.5), 0.02)
      .box([w - 0.06, h - 0.18, d - 0.12], [0, 0.07, -0.01], main(0.95, tile, 0.6), 0.05)
      .box([w, 0.12, d - 0.04], [0, h - 0.13, 0], main(1.08, tile, 0.6), 0.045);
    const doors = cells(w - 0.16);
    const width = (w - 0.16) / doors.length - 0.05;
    // 矮柜是上下两层抽屉，高柜是两扇门。
    const drawers = h < 1.5 ? 2 : 1;
    for (const x of doors) {
      for (let i = 0; i < drawers; i++) {
        const tall = (h - 0.32) / drawers;
        const y = 0.12 + i * tall;
        m.box([width, tall - 0.05, 0.05], [x, y, d / 2 - 0.08], main(1.14, tile, 0.4), 0.03);
        const knob = drawers > 1 ? x : x + (width / 2 - 0.1);
        m.ball(0.05, [knob, y + tall / 2, d / 2 - 0.055], BRASS, 1, 1);
      }
    }
    return m.build();
  },
  shelf({ w, h, d }, tile) {
    const m = new Model().box([w - 0.1, h - 0.06, 0.06], [0, 0.02, -d / 2 + 0.08], main(0.74, tile), 0.02);
    for (const x of [-1, 1]) {
      m.box([0.09, h - 0.02, d - 0.16], [x * (w / 2 - 0.07), 0, -0.02], main(0.95, tile), 0.03);
    }
    const rows = Math.min(8, Math.max(2, Math.round(h * 2)));
    const groups = Math.min(4, Math.max(1, Math.round(w - 0.36)));
    const span = (w - 0.36) / groups;
    for (let i = 0; i <= rows; i++) {
      const y = (i / rows) * (h - 0.08);
      m.box([w - 0.12, 0.06, d - 0.18], [0, y, -0.02], main(1.06, tile), 0.02);
      if (i === rows) break;
      // 每层放几本颜色不同的书。
      const room = (h - 0.08) / rows - 0.1;
      for (let k = 0; k < groups; k++) {
        const x = (k + 0.5 - groups / 2) * span;
        const [wide, thin] = [BOOKS[(i * 3 + k * 5) % BOOKS.length]!, BOOKS[(i + k * 3 + 2) % BOOKS.length]!];
        m.box([span * 0.46, room * 0.86, d * 0.42], [x - span * 0.12, y + 0.06, -0.08], fixed(wide), 0.02);
        m.box([span * 0.19, room * 0.7, d * 0.42], [x + span * 0.31, y + 0.06, -0.08], fixed(thin), 0.02);
      }
    }
    return m.build();
  },
  lamp({ h }) {
    const top = Math.min(h, 1) * 0.94;
    return new Model()
      .drum(0.2, 0.25, 0.08, [0, 0, 0], main(0.72))
      .drum(0.045, 0.045, top - 0.4, [0, 0.06, 0], main(0.72), 8)
      .drum(0.17, 0.3, 0.32, [0, top - 0.36, 0], main(1.15))
      .ball(0.13, [0, top - 0.34, 0], GLOW)
      .build();
  },
  /** 石头灯笼：细柱托着亮着的灯室，上面盖一片四角顶。 */
  stoneLantern({ w, h, d }, tile) {
    const r = Math.min(w, d) * 0.5;
    const light = Math.min(0.42, h * 0.24);
    const shelf = h - light - Math.min(0.62, h * 0.34);
    const cap = shelf + light + 0.08;
    const m = new Model()
      .box([r * 1.3, 0.14, r * 1.3], [0, 0, 0], main(0.8, tile), 0.04)
      .drum(r * 0.26, r * 0.36, shelf - 0.12, [0, 0.12, 0], main(0.92, tile), 8)
      .box([r * 1.16, 0.12, r * 1.16], [0, shelf - 0.02, 0], main(0.86, tile), 0.04)
      .box([r * 0.7, light, r * 0.7], [0, shelf + 0.08, 0], GLOW, 0.03);
    for (const [x, z] of corners({ w: r * 0.92, d: r * 0.92 }, 0.05)) {
      m.box([0.1, light, 0.1], [x, shelf + 0.08, z], main(0.94, tile), 0.02);
    }
    // 四边形的圆台转 45°，边与底座平行。
    m.drum(r * 0.2, r * 1.3, h - 0.14 - cap, [0, cap, 0], main(0.84, tile), 4);
    m.last().rotateY(Math.PI / 4);
    return m.ball(0.09, [0, h - 0.1, 0], main(1, tile), 1, 2).build();
  },
  streetLamp({ h }) {
    return new Model()
      .drum(0.17, 0.27, 0.26, [0, 0, 0], main(0.7), 16)
      .drum(0.075, 0.1, h - 0.86, [0, 0.2, 0], main(0.84), 12)
      .drum(0.15, 0.15, 0.06, [0, h * 0.5, 0], main(0.7), 12)
      .drum(0.25, 0.14, 0.1, [0, h - 0.74, 0], main(0.7), 12)
      .drum(0.24, 0.18, 0.4, [0, h - 0.64, 0], GLOW, 8)
      .drum(0.07, 0.33, 0.2, [0, h - 0.26, 0], main(0.76), 12)
      .ball(0.06, [0, h - 0.06, 0], main(0.7), 1, 1)
      .build();
  },
  /** 左右各挑一盏的路灯。 */
  twinLamp({ w, h }) {
    const reach = Math.min(0.28, w * 0.28);
    const m = new Model()
      .drum(0.17, 0.27, 0.26, [0, 0, 0], main(0.7), 16)
      .drum(0.07, 0.095, h - 0.34, [0, 0.2, 0], main(0.84), 12)
      .ball(0.09, [0, h - 0.1, 0], main(0.7), 1, 2)
      .rod([-reach, h - 0.24, 0], [reach, h - 0.24, 0], 0.045, main(0.78), 9);
    for (const x of [-1, 1]) {
      m.drum(0.06, 0.2, 0.14, [x * reach, h - 0.36, 0], main(0.72), 12);
      m.ball(0.17, [x * reach, h - 0.46, 0], GLOW, 1, 2);
    }
    return m.build();
  },
  wallLamp({ h, d }) {
    const y = Math.min(h, 1) * 0.44;
    return new Model()
      .box([0.26, 0.42, 0.07], [0, y - 0.1, -d / 2 + 0.05], main(0.7), 0.03)
      .rod([0, y + 0.16, -d / 2 + 0.06], [0, y + 0.22, -d / 2 + 0.34], 0.035, main(0.7))
      .drum(0.2, 0.2, 0.05, [0, y + 0.18, -d / 2 + 0.36], main(0.76))
      .drum(0.14, 0.12, 0.3, [0, y - 0.11, -d / 2 + 0.36], GLOW, 8)
      .build();
  },
  hangingLamp({ w, h, d }) {
    const r = Math.min(w, d, h * 1.2) * 0.4;
    // 灯罩越大，自身也越高，灯泡不会垂到占地下面。
    const k = Math.max(1, r / 0.48);
    return new Model()
      .drum(0.1, 0.1, 0.05, [0, h - 0.06, 0], main(0.7))
      .drum(0.022, 0.022, h - 0.03 - 0.42 * k, [0, 0.42 * k, 0], main(0.6), 6)
      .drum(r * 0.32, r, 0.3 * k, [0, 0.16 * k, 0], main(1.1))
      .ball(r * 0.42, [0, 0.17 * k, 0], GLOW, 0.8)
      .build();
  },
} satisfies Record<string, Builder>;
