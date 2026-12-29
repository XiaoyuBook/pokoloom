import * as fc from "fast-check";
import { expect, it } from "vitest";
import { type Label, declutter, dodge } from "../src/render/declutter";

const label = (x: number, y: number, weight = 0, depth = 0): Label => ({
  x,
  y,
  width: 90,
  height: 28,
  weight,
  depth,
});
/** 按像素数两块文字重叠了多宽、多高。 */
const shared = (a: Label, b: Label) => ({
  x: Math.min(a.x + a.width / 2, b.x + b.width / 2) - Math.max(a.x - a.width / 2, b.x - b.width / 2),
  y: Math.min(a.y, b.y) - Math.max(a.y - a.height, b.y - b.height),
});
const collide = (a: Label, b: Label) => shared(a, b).x > 4 && shared(a, b).y > 4;

it("最小的窗口里挤在一起的地名只留近的，建过东西的优先", () => {
  const [near, far] = [label(212, 366, 0, 0.98), label(268, 368, 0, 0.99)];
  expect(declutter([far, near])).toEqual(new Set([near]));
  const built = { ...far, weight: 1 };
  expect(declutter([near, built])).toEqual(new Set([built]));
  expect(declutter([near, label(400, 366)]).size).toBe(2);
});

it("挪开的文字离原处最近，不和别的重叠，也不伸到外面；本来就在空处的不动", async () => {
  const area = { left: 40, right: 420, top: 10, bottom: 290 };
  const block = fc.record({
    x: fc.integer({ min: 0, max: 460 }),
    y: fc.integer({ min: 0, max: 340 }),
    width: fc.integer({ min: 20, max: 460 }),
    height: fc.integer({ min: 16, max: 340 }),
    weight: fc.constant(0),
    depth: fc.constant(0),
  });
  const size = { width: 130, height: 40, weight: Infinity, depth: 0 };
  await fc.assert(
    fc.property(
      fc.integer({ min: -200, max: 700 }),
      fc.integer({ min: -200, max: 500 }),
      fc.array(block, { maxLength: 3 }),
      (x, y, taken) => {
        const from = { ...size, x, y };
        const to = dodge(from, taken, area);
        expect(to.x).toBeGreaterThanOrEqual(area.left + 65);
        expect(to.x).toBeLessThanOrEqual(area.right - 65);
        expect(to.y).toBeGreaterThanOrEqual(area.top + 40);
        expect(to.y).toBeLessThanOrEqual(area.bottom);
        // 一处一处地找，和它比远近。
        let best = Infinity;
        for (let left = area.left; left + 130 <= area.right; left++) {
          for (let bottom = area.top + 40; bottom <= area.bottom; bottom++) {
            const place = { ...size, x: left + 65, y: bottom };
            const [dx, dy] = [place.x - x, place.y - y];
            if (dx * dx + dy * dy >= best) continue;
            if (taken.every((one) => shared(place, one).x <= 0 || shared(place, one).y <= 0)) best = dx * dx + dy * dy;
          }
        }
        if (best === Infinity) return;
        expect(taken.some((one) => collide(to, one))).toBe(false);
        // 大小可能是奇数，边会落在半个像素上。
        expect(Math.hypot(to.x - x, to.y - y)).toBeLessThanOrEqual(Math.sqrt(best) + 1);
      },
    ),
    { numRuns: 200 },
  );
});

it("显示的互不重叠，没显示的一定是被更重要的挡住，与传入的顺序无关", async () => {
  const labels = fc.uniqueArray(
    fc.record({
      x: fc.integer({ min: 0, max: 600 }),
      y: fc.integer({ min: 0, max: 400 }),
      width: fc.integer({ min: 20, max: 160 }),
      height: fc.integer({ min: 16, max: 48 }),
      weight: fc.constantFrom(0, 0, 1, Infinity),
      depth: fc.nat(1e6).map((d) => d / 1e6),
    }),
    { maxLength: 14, selector: (l) => `${l.weight}/${l.depth}` },
  );
  const cases = labels.chain((all) =>
    fc.record({ all: fc.constant(all), shuffled: fc.shuffledSubarray(all, { minLength: all.length }) }),
  );
  await fc.assert(
    fc.property(cases, ({ all, shuffled }) => {
      const shown = declutter(all);
      for (const a of all) {
        const others = [...shown].filter((b) => b !== a && collide(a, b));
        if (shown.has(a)) expect(others).toEqual([]);
        else
          expect(
            others.some((b) => b.weight > a.weight || (b.weight === a.weight && b.depth < a.depth)),
          ).toBe(true);
      }
      expect(declutter(shuffled)).toEqual(shown);
    }),
    { numRuns: 500 },
  );
});
