import * as fc from "fast-check";
import { Color, Vector3, Vector4 } from "three";
import { describe, expect, it } from "vitest";
import { BUILD, LUMINOUS, type ShapeKind, buildShape } from "../src/render/shapes";
import { LAMPS, lampAtop, lampIn, nearest } from "../src/render/world/lamps";
import { Daylight } from "../src/render/world/light";

const kinds = Object.keys(BUILD) as ShapeKind[];
const shape = (kind: ShapeKind, simple = false) =>
  buildShape({ kind, tile: "plain", sure: true, mount: "floor" }, { x: 1, y: 3, z: 1 }, simple);

describe("昼夜的光线", () => {
  it("白天和夜晚之间连续过渡，来回变也回到原来的颜色", async () => {
    const light = new Daylight();
    const read = () => ({
      colors: Object.values(light.color).map((c) => c.getHex()),
      power: { ...light.power },
    });
    const day = read();
    light.blend(1);
    const night = read();
    expect(night.colors).not.toEqual(day.colors);
    expect(night.power.sun).toBeLessThan(day.power.sun);
    await fc.assert(
      fc.property(fc.integer({ min: 0, max: 1000 }), (n) => {
        light.blend(n / 1000);
        const { sun, sky, around } = light.power;
        for (const v of [sun, sky, around]) expect(v).toBeGreaterThan(0);
        expect(sun).toBeGreaterThanOrEqual(night.power.sun - 1e-9);
        expect(sun).toBeLessThanOrEqual(day.power.sun + 1e-9);
      }),
    );
    light.blend(0);
    expect(read()).toEqual(day);
  });

  /** 材质和灯直接引用这些颜色，换成新的对象它们就不会跟着变。 */
  it("过渡时改的是同一批颜色对象", () => {
    const light = new Daylight();
    const before: Color[] = Object.values(light.color);
    light.blend(0.5);
    Object.values(light.color).forEach((c, i) => expect(c).toBe(before[i]));
  });
});

describe("灯火", () => {
  it("每一种灯都找得到发亮的地方，其余的都不当作灯", () => {
    for (const simple of [false, true]) {
      for (const kind of kinds) {
        const geometry = shape(kind, simple);
        const lamp = lampIn(geometry);
        expect(lamp !== null, kind).toBe(LUMINOUS.has(kind));
        if (!lamp) continue;
        geometry.computeBoundingBox();
        const inside = geometry.boundingBox!.clone().expandByScalar(1e-3);
        expect(inside.containsPoint(new Vector3(lamp.x, lamp.y, lamp.z)), kind).toBe(true);
        // 照得到自己脚下的地面。
        expect(lamp.w, kind).toBeGreaterThan(lamp.y);
      }
    }
  });

  it("窗玻璃透光，但不照亮周围", () => {
    const paint = shape("window").getAttribute("paint");
    const lit = Array.from({ length: paint.count }, (_, i) => paint.getW(i));
    expect(Math.max(...lit)).toBeGreaterThan(0);
    expect(lampIn(shape("window"))).toBeNull();
    expect(lampAtop({ x: 1, y: 2, z: 1 }).w).toBeGreaterThan(2);
  });

  it("只点亮离镜头最近的几盏，用不到的位置不影响结果", async () => {
    const lamp = fc.tuple(fc.integer({ min: 0, max: 160 }), fc.integer({ min: 0, max: 160 }));
    await fc.assert(
      fc.property(fc.array(lamp, { maxLength: 60 }), lamp, (all, [ex, ez]) => {
        const eye = new Vector3(ex, 0, ez);
        const lamps = all.map(([x, z]) => new Vector4(x, 0, z, 5));
        const slots = Array.from({ length: LAMPS }, () => new Vector4(-1, -1, -1, -1));
        const count = nearest(lamps, eye, slots);
        expect(count).toBe(Math.min(LAMPS, lamps.length));
        // 坐标都是整数，平方是精确的。开方以后，同样远的两盏可能差在最后一位上。
        const far = ({ x, z }: Vector4) => (x - ex) ** 2 + (z - ez) ** 2;
        const expected = lamps.map(far).sort((a, b) => a - b).slice(0, LAMPS);
        expect(slots.slice(0, count).map(far)).toEqual(expected);
      }),
      { examples: [[[[112, 3], [56, 39]], [147, 119]]] },
    );
  });
});
