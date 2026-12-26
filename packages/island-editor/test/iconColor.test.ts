import * as fc from "fast-check";
import { Color } from "three";
import { describe, expect, it } from "vitest";
import { dominantColor, plantColors, vividColor } from "../src/core";
import { cubeIcon } from "./icons";

const pixels = (size: number, data: ArrayLike<number>) => ({ width: size, height: size, data });
const rgb = (hex: string | null) => {
  const value = Number.parseInt(hex!.slice(1), 16);
  return [value >> 16, (value >> 8) & 255, value & 255] as const;
};
const distance = (a: readonly number[], b: readonly number[]) =>
  Math.hypot(...a.map((v, i) => v - b[i]!));

describe("图标主色", () => {
  it("取方块受光的颜色，不受描边、阴影面和透明像素里的杂色影响", async () => {
    await fc.assert(
      fc.property(
        fc.constantFrom(32, 72, 128),
        fc.float({ min: 0, max: 1, noNaN: true }),
        fc.float({ min: Math.fround(0.4), max: Math.fround(0.9), noNaN: true }),
        fc.float({ min: Math.fround(0.4), max: Math.fround(0.65), noNaN: true }),
        (size, hue, saturation, lightness) => {
          const body = new Color().setHSL(hue, saturation, lightness).toArray();
          const color = body.map((c) => Math.round(c * 255)) as [number, number, number];
          const found = rgb(dominantColor(pixels(size, cubeIcon(size, color))));
          expect(distance(found, color)).toBeLessThan(60);
          // 描边换成任何深色都不影响结果。
          const other = dominantColor(pixels(size, cubeIcon(size, color, [4, 4, 40])));
          expect(distance(rgb(other), found)).toBeLessThan(3);
        },
      ),
    );
  });

  it("整个图标都很暗时仍给出它自己的颜色", () => {
    const found = rgb(dominantColor(pixels(72, cubeIcon(72, [34, 32, 40]))));
    expect(distance(found, [34, 32, 40])).toBeLessThan(16);
  });

  it("内部的深色线条比本体面积还大时，仍取本体颜色", () => {
    const icon = cubeIcon(64, [200, 150, 90]);
    for (let y = 0; y < 64; y++) {
      for (let x = 0; x < 64; x++) {
        if (y % 8 < 5 && icon[(y * 64 + x) * 4 + 3] === 255)
          icon.set([22, 18, 26], (y * 64 + x) * 4);
      }
    }
    expect(distance(rgb(dominantColor(pixels(64, icon))), [200, 150, 90])).toBeLessThan(45);
  });

  it("面积大的颜色胜出，小块装饰不影响", () => {
    const icon = cubeIcon(64, [120, 160, 90]);
    for (let y = 28; y < 38; y++)
      for (let x = 28; x < 38; x++) icon.set([230, 30, 40], (y * 64 + x) * 4);
    const [r, g] = rgb(dominantColor(pixels(64, icon)));
    expect(g).toBeGreaterThan(r);
  });

  it("只有一两个像素宽的细线也能取到颜色", () => {
    const icon = new Uint8Array(64 * 64 * 4);
    for (let y = 0; y < 64; y++) icon.set([200, 120, 40, 255], (y * 64 + 30) * 4);
    expect(distance(rgb(dominantColor(pixels(64, icon))), [200, 120, 40])).toBeLessThan(4);
  });

  it("全透明或空图没有主色", () => {
    expect(dominantColor(pixels(8, new Uint8Array(8 * 8 * 4).fill(120)))).toBeNull();
    expect(dominantColor(pixels(0, []))).toBeNull();
  });
});

/** 按 72 格的画布涂色，`paint` 返回 null 时透明。 */
const draw = (paint: (x: number, y: number) => readonly [number, number, number] | null) => {
  const data = new Uint8Array(72 * 72 * 4);
  for (let y = 0; y < 72; y++) {
    for (let x = 0; x < 72; x++) {
      const color = paint(x, y);
      if (color) data.set([...color, 255], (y * 72 + x) * 4);
    }
  }
  return pixels(72, data);
};
/** 一团圆形的枝叶，上面排着几个小圆果，下面一截树干。 */
const bush = (
  leaf: readonly [number, number, number],
  fruit: readonly [number, number, number] | null,
) =>
  draw((x, y) => {
    if (Math.hypot(x - 36, y - 30) < 24) {
      const dot = Math.hypot((x % 14) - 7, (y % 14) - 7) < 3.4;
      return dot && fruit ? fruit : leaf;
    }
    return Math.abs(x - 36) < 4 && y > 30 && y < 66 ? [96, 60, 34] : null;
  });

describe("草木与屋顶的颜色", () => {
  it("枝叶取绿色，花果取剩下的里面鲜艳的那种，泥土和枝干不算", async () => {
    const leaves = fc.constantFrom([92, 170, 60], [150, 200, 70], [60, 140, 90]) as fc.Arbitrary<
      [number, number, number]
    >;
    const fruits = fc.constantFrom([226, 52, 48], [240, 150, 40], [90, 110, 230], [236, 120, 190]) as fc.Arbitrary<
      [number, number, number]
    >;
    await fc.assert(
      fc.property(leaves, fruits, (leaf, fruit) => {
        const found = plantColors(bush(leaf, fruit));
        expect(distance(rgb(found.leaf), leaf)).toBeLessThan(6);
        expect(distance(rgb(found.bloom), fruit)).toBeLessThan(6);
        expect(plantColors(bush(leaf, null))).toEqual({ leaf: found.leaf, bloom: null });
      }),
    );
  });

  it("白花也算花，没有绿色时没有枝叶的颜色", () => {
    expect(distance(rgb(plantColors(bush([92, 170, 60], [250, 250, 246])).bloom), [250, 250, 246])).toBeLessThan(8);
    expect(plantColors(bush([226, 90, 48], null)).leaf).toBeNull();
    expect(plantColors(draw(() => null))).toEqual({ leaf: null, bloom: null });
  });

  it("白墙上的彩色屋顶：取屋顶的颜色，整个都很淡时没有", () => {
    const house = (roof: readonly [number, number, number]) =>
      draw((x, y) => (x < 10 || x > 62 || y < 14 || y > 62 ? null : y < 32 ? roof : [238, 232, 224]));
    expect(distance(rgb(vividColor(house([232, 122, 48]))), [232, 122, 48])).toBeLessThan(6);
    // 面积只按主色算的话会得到白墙。
    expect(distance(rgb(dominantColor(house([232, 122, 48]))), [238, 232, 224])).toBeLessThan(8);
    expect(vividColor(house([214, 210, 206]))).toBeNull();
  });
});
