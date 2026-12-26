import * as fc from "fast-check";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { type ColorSource, IconColors } from "../src/render/iconColors";

/** 由测试决定何时到下一帧。 */
let frames = new Map<number, () => void>();
beforeEach(() => {
  frames = new Map();
  let next = 1;
  vi.stubGlobal("requestAnimationFrame", (run: () => void) => {
    frames.set(next, run);
    return next++;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => frames.delete(id));
});
afterEach(() => vi.unstubAllGlobals());
const frame = () => {
  const due = [...frames.values()];
  frames.clear();
  for (const run of due) run();
};
const settled = () => new Promise((done) => setImmediate(done));

function manual() {
  const pending: { key: string; finish: (color: string | null) => void }[] = [];
  const color = vi.fn(
    (key: string) =>
      new Promise<string | null>((finish) => {
        pending.push({ key, finish });
      }),
  );
  return { source: { color } satisfies ColorSource, color, pending };
}

it("取到颜色后触发一次重新上色，同一帧的合并，每种物件只取一次", async () => {
  const onChange = vi.fn();
  const colors = new IconColors(onChange);
  expect(colors.get("a")).toBeNull();
  const { source, color, pending } = manual();
  colors.use(source);
  for (const key of ["a", "b", "c", "a"]) expect(colors.get(key)).toBeNull();
  expect(color).toHaveBeenCalledTimes(3);
  pending[0]!.finish("#111111");
  pending[1]!.finish("#222222");
  pending[2]!.finish(null);
  await settled();
  expect(onChange).not.toHaveBeenCalled();
  frame();
  expect(onChange.mock.calls).toEqual([[new Set(["a", "b"])]]);
  expect([colors.get("a"), colors.get("b"), colors.get("c")]).toEqual(["#111111", "#222222", null]);
  expect(color).toHaveBeenCalledTimes(3);
  frame();
  expect(onChange).toHaveBeenCalledOnce();
});

it("换素材包后旧颜色清空，等待中的重新上色取消", async () => {
  const onChange = vi.fn();
  const colors = new IconColors(onChange);
  const first = manual();
  colors.use(first.source);
  colors.get("a");
  colors.get("late");
  first.pending[0]!.finish("#111111");
  await settled();
  colors.use(null);
  frame();
  expect(onChange).not.toHaveBeenCalled();
  expect(colors.get("a")).toBeNull();
  const second = manual();
  colors.use(second.source);
  expect(colors.get("a")).toBeNull();
  colors.get("late");
  first.pending[1]!.finish("#999999");
  await settled();
  frame();
  expect(colors.get("late")).toBeNull();
  expect(onChange).not.toHaveBeenCalled();
  second.pending[0]!.finish("#222222");
  await settled();
  frame();
  expect(onChange.mock.calls).toEqual([[new Set(["a"])]]);
  expect(colors.get("a")).toBe("#222222");
});

it("任意顺序的取色、读完、换包和换帧：只给出当前素材包的颜色，取到的都会通知", async () => {
  const step = fc.record({
    kind: fc.constantFrom("get", "get", "finish", "finish", "frame", "use"),
    n: fc.nat(100),
  });
  await fc.assert(
    fc.asyncProperty(fc.array(step, { maxLength: 40, size: "max" }), async (steps) => {
      frames.clear();
      const told = new Map<string, string>();
      const colors = new IconColors((keys) => {
        for (const key of keys) told.set(key, colors.get(key)!);
      });
      const pending: { pack: number; key: string; finish: (color: string) => void }[] = [];
      let pack = 0;
      let expected = new Map<string, string>();
      const use = () => {
        const mine = ++pack;
        expected = new Map();
        told.clear();
        colors.use({
          color: (key) => new Promise((finish) => pending.push({ pack: mine, key, finish })),
        });
      };
      use();
      for (const { kind, n } of steps) {
        if (kind === "get") colors.get(`k${n % 6}`);
        if (kind === "use") use();
        if (kind === "frame") frame();
        if (kind === "finish" && pending.length > 0) {
          const [done] = pending.splice(n % pending.length, 1);
          const color = `${done!.pack}:${done!.key}`;
          done!.finish(color);
          if (done!.pack === pack) expected.set(done!.key, color);
          await settled();
        }
        for (const [key, color] of expected) expect(colors.get(key)).toBe(color);
      }
      frame();
      expect(told).toEqual(expected);
    }),
  );
});
