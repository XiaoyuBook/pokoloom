import * as fc from "fast-check";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { Arrivals } from "../src/render/Arrivals";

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
  const read = vi.fn(
    (key: string) =>
      new Promise<string | null>((finish) => {
        pending.push({ key, finish });
      }),
  );
  return { read, pending };
}

it("取到后通知一次，同一帧的合并，每样只取一次", async () => {
  const onChange = vi.fn();
  const arrivals = new Arrivals<string>(onChange);
  expect(arrivals.get("a")).toBeNull();
  const { read, pending } = manual();
  arrivals.use(read);
  for (const key of ["a", "b", "c", "a"]) expect(arrivals.get(key)).toBeNull();
  expect(read).toHaveBeenCalledTimes(3);
  pending[0]!.finish("#111111");
  pending[1]!.finish("#222222");
  pending[2]!.finish(null);
  await settled();
  expect(onChange).not.toHaveBeenCalled();
  frame();
  expect(onChange.mock.calls).toEqual([[new Set(["a", "b"])]]);
  expect([arrivals.get("a"), arrivals.get("b"), arrivals.get("c")]).toEqual(["#111111", "#222222", null]);
  expect(read).toHaveBeenCalledTimes(3);
  frame();
  expect(onChange).toHaveBeenCalledOnce();
});

it("换来源后旧结果清空，等待中的通知取消", async () => {
  const onChange = vi.fn();
  const arrivals = new Arrivals<string>(onChange);
  const first = manual();
  arrivals.use(first.read);
  arrivals.get("a");
  arrivals.get("late");
  first.pending[0]!.finish("#111111");
  await settled();
  arrivals.use(null);
  frame();
  expect(onChange).not.toHaveBeenCalled();
  expect(arrivals.get("a")).toBeNull();
  const second = manual();
  arrivals.use(second.read);
  expect(arrivals.get("a")).toBeNull();
  arrivals.get("late");
  first.pending[1]!.finish("#999999");
  await settled();
  frame();
  expect(arrivals.get("late")).toBeNull();
  expect(onChange).not.toHaveBeenCalled();
  second.pending[0]!.finish("#222222");
  await settled();
  frame();
  expect(onChange.mock.calls).toEqual([[new Set(["a"])]]);
  expect(arrivals.get("a")).toBe("#222222");
});

it("任意顺序的询问、读完、换来源和换帧：只给出当前来源的结果，取到的都会通知", async () => {
  const step = fc.record({
    kind: fc.constantFrom("get", "get", "finish", "finish", "frame", "use"),
    n: fc.nat(100),
  });
  await fc.assert(
    fc.asyncProperty(fc.array(step, { maxLength: 40, size: "max" }), async (steps) => {
      frames.clear();
      const told = new Map<string, string>();
      const arrivals = new Arrivals<string>((keys) => {
        for (const key of keys) told.set(key, arrivals.get(key)!);
      });
      const pending: { pack: number; key: string; finish: (color: string) => void }[] = [];
      let pack = 0;
      let expected = new Map<string, string>();
      const use = () => {
        const mine = ++pack;
        expected = new Map();
        told.clear();
        arrivals.use((key) => new Promise((finish) => pending.push({ pack: mine, key, finish })));
      };
      use();
      for (const { kind, n } of steps) {
        if (kind === "get") arrivals.get(`k${n % 6}`);
        if (kind === "use") use();
        if (kind === "frame") frame();
        if (kind === "finish" && pending.length > 0) {
          const [done] = pending.splice(n % pending.length, 1);
          const color = `${done!.pack}:${done!.key}`;
          done!.finish(color);
          if (done!.pack === pack) expected.set(done!.key, color);
          await settled();
        }
        for (const [key, color] of expected) expect(arrivals.get(key)).toBe(color);
      }
      frame();
      expect(told).toEqual(expected);
    }),
  );
});
