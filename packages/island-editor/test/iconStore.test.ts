import * as fc from "fast-check";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { type AssetPackSource, ICON_LIMITS, IconStore, parsePack } from "../src/core";
import { ICON_MANIFEST, cubeIcon, memoryPack, png } from "./icons";

const contents = parsePack(JSON.stringify(ICON_MANIFEST));
if (contents.kind !== "icons") throw new Error("应认作图标包");
const { manifest } = contents;
const key = (id: number) => `test:item/${id}`;
const path = (id: number) => `icons/item_${String(id).padStart(4, "0")}.png`;
const GOOD = png(4, 4, cubeIcon(4, [90, 120, 60]));
const settled = () => new Promise((done) => setImmediate(done));

/** 还没有释放的对象地址。 */
const live = new Set<string>();
const leftovers: (() => Promise<void>)[] = [];
beforeEach(() => {
  live.clear();
  leftovers.length = 0;
  let next = 0;
  vi.spyOn(URL, "createObjectURL").mockImplementation(() => {
    const url = `blob:test/${next++}`;
    live.add(url);
    return url;
  });
  vi.spyOn(URL, "revokeObjectURL").mockImplementation((url) => {
    if (!live.delete(url)) throw new Error(`重复释放 ${url}`);
  });
});
afterEach(async () => {
  while (leftovers.length > 0) await leftovers.pop()!();
  vi.restoreAllMocks();
});

/** 读取何时完成由测试决定。 */
function manualSource() {
  const pending: { path: string; finish: (bytes?: BlobPart | null) => void }[] = [];
  const reads: string[] = [];
  const optionsSeen: (number | undefined)[] = [];
  const source: AssetPackSource = {
    read: (path, options) => {
      reads.push(path);
      optionsSeen.push(options?.maxBytes);
      return new Promise((done) =>
        pending.push({
          path,
          finish: (bytes = GOOD) => done(bytes === null ? null : new Blob([bytes])),
        }),
      );
    },
  };
  leftovers.push(async () => {
    while (pending.length > 0) {
      pending.shift()!.finish(null);
      await settled();
    }
  });
  return { source, pending, reads, optionsSeen };
}

describe("按需读取图标", () => {
  it("缺图、坏图和超大图分别说明，并且不留下对象地址", async () => {
    const huge = new Uint8Array(ICON_LIMITS.bytes + 1);
    huge.set(GOOD);
    const { source } = memoryPack({
      [path(1)]: GOOD,
      [path(3)]: "这不是图片",
      [path(4)]: png(ICON_LIMITS.side + 1, 1),
      [path(5)]: huge,
      [path(6)]: GOOD.slice(0, 20),
      [path(7)]: png(0, 8),
      [path(8)]: png(ICON_LIMITS.side, ICON_LIMITS.side),
    });
    const store = new IconStore(source, manifest);
    for (let id = 1; id <= 8; id++) store.acquire(key(id), () => {});
    store.acquire("other:item/1", () => {});
    await settled();
    await settled();
    const reason = (id: number) => {
      const state = store.peek(key(id));
      return state.status === "missing" ? state.reason : state.status;
    };
    expect(reason(1)).toBe("ready");
    expect(reason(2)).toBeNull();
    expect(reason(3)).toContain("损坏");
    expect(reason(4)).toContain("边长");
    expect(reason(5)).toContain("过大");
    expect(reason(6)).toContain("损坏");
    expect(reason(7)).toContain("损坏");
    expect(reason(8)).toBe("ready");
    expect(store.peek("other:item/1")).toEqual({ status: "missing", reason: null });
    expect(live.size).toBe(2);
    store.dispose();
    expect(live.size).toBe(0);
  });

  it("读取出错只影响这一个图标", async () => {
    const source: AssetPackSource = {
      read: async (p) => {
        if (p === path(1)) throw new Error("磁盘断开");
        return new Blob([GOOD]);
      },
    };
    const store = new IconStore(source, manifest);
    const notify = vi.fn();
    store.acquire(key(1), notify);
    store.acquire(key(2), () => {});
    await settled();
    expect(store.peek(key(1))).toEqual({ status: "missing", reason: "磁盘断开" });
    expect(notify).toHaveBeenCalledOnce();
    expect(store.peek(key(2)).status).toBe("ready");
  });

  it("一时没读到的图标，滚回来时再读；次数有上限，图本身坏了就不再读", async () => {
    let failing = 1;
    const reads: string[] = [];
    const source: AssetPackSource = {
      read: async (p) => {
        reads.push(p);
        if (p === path(2)) return new Blob(["坏图"]);
        if (p === path(3)) return null;
        if (p === path(1) && failing-- <= 0) return new Blob([GOOD]);
        throw new Error("磁盘忙");
      },
    };
    const store = new IconStore(source, manifest);
    const look = async (id: number) => {
      const release = store.acquire(key(id), () => {});
      await settled();
      await settled();
      const state = store.peek(key(id));
      release();
      return state.status;
    };
    expect(await look(1)).toBe("missing");
    expect(reads).toHaveLength(1);
    expect(await look(1)).toBe("ready");
    const count = (id: number) => reads.filter((p) => p === path(id)).length;
    for (let i = 0; i < 20; i++) for (const id of [2, 3, 4]) await look(id);
    expect([count(2), count(3), count(4)]).toEqual([1, 1, ICON_LIMITS.attempts]);
    expect(ICON_LIMITS.attempts).toBeLessThan(6);
  });

  it("一直显示着的图标没读到时不会自己反复读", async () => {
    const read = vi.fn(async () => Promise.reject(new Error("磁盘忙")));
    const store = new IconStore({ read }, manifest);
    store.acquire(key(1), () => {});
    store.acquire(key(1), () => {})();
    for (let i = 0; i < 20; i++) await settled();
    expect(read).toHaveBeenCalledOnce();
  });

  it("取色一时没读到时排到后面再试，次数有上限", async () => {
    let failing = 1;
    const read = vi.fn(async (p: string) => {
      if (p === path(1) && failing-- <= 0) return new Blob([GOOD]);
      throw new Error("磁盘忙");
    });
    const decode = async () => ({ width: 1, height: 1, data: [200, 100, 50, 255] });
    const store = new IconStore({ read }, manifest, decode);
    expect(await store.color(key(1))).toBe("#c86432");
    expect(await store.color(key(2))).toBeNull();
    expect(read.mock.calls.filter(([p]) => p === path(2))).toHaveLength(ICON_LIMITS.attempts);
  });

  it("排队时移走再移回来，仍会读取", async () => {
    const { source, pending } = manualSource();
    const store = new IconStore(source, manifest);
    for (let id = 0; id < ICON_LIMITS.active; id++) store.acquire(key(id), () => {});
    store.acquire(key(50), () => {})();
    store.acquire(key(50), () => {});
    while (pending.length > 0) {
      pending.shift()!.finish();
      await settled();
    }
    expect(store.peek(key(50)).status).toBe("ready");
  });

  it("刚离开画面的图标最后释放，不管它多早开始显示", async () => {
    const all = Object.fromEntries(Array.from({ length: 1000 }, (_, id) => [path(id), GOOD]));
    const store = new IconStore(memoryPack(all).source, manifest);
    const releaseFirst = store.acquire(key(0), () => {});
    const others = Array.from({ length: ICON_LIMITS.idle }, (_, i) =>
      store.acquire(key(i + 1), () => {}),
    );
    for (let i = 0; i < 400; i++) await settled();
    for (const release of others) release();
    releaseFirst();
    expect(live.size).toBe(ICON_LIMITS.idle);
    expect(store.peek(key(0)).status).toBe("ready");
    expect(store.peek(key(1)).status).toBe("loading");
  });

  it("浏览器解不开的图改用默认外观，过期的报告不影响新图", async () => {
    const store = new IconStore(memoryPack({ [path(1)]: GOOD }).source, manifest);
    store.acquire(key(1), () => {});
    await settled();
    store.reject(key(1), "blob:old");
    expect(store.peek(key(1)).status).toBe("ready");
    store.reject(key(1), [...live][0]!);
    expect(store.peek(key(1))).toMatchObject({ status: "missing", reason: expect.any(String) });
    expect(live.size).toBe(0);
  });

  it("快速滚过上千行时，同时读取有上限，滚走的不再读，停下的位置先读", async () => {
    const { source, pending, reads } = manualSource();
    const store = new IconStore(source, manifest);
    const page = 20;
    for (let first = 0; first < 3000; first += page) {
      const releases = Array.from({ length: page }, (_, i) =>
        store.acquire(key(first + i), () => {}),
      );
      if (first < 3000 - page) for (const release of releases) release();
    }
    expect(reads).toHaveLength(ICON_LIMITS.active);
    while (pending.length > 0) {
      expect(pending.length).toBeLessThanOrEqual(ICON_LIMITS.active);
      pending.shift()!.finish();
      await settled();
    }
    expect(reads).toHaveLength(ICON_LIMITS.active + page);
    expect(new Set(reads.slice(ICON_LIMITS.active))).toEqual(
      new Set(Array.from({ length: page }, (_, i) => path(2980 + i))),
    );
  });

  it("排队的图标里，最后出现在画面上的先读", async () => {
    const { source, pending, reads } = manualSource();
    const store = new IconStore(source, manifest);
    for (let id = 0; id < 40; id++) store.acquire(key(id), () => {});
    pending.shift()!.finish();
    await settled();
    expect(reads.at(-1)).toBe(path(39));
    store.dispose();
  });

  it("取色排在正在显示的图标后面，同一个图标只读一次", async () => {
    const { source, pending, reads } = manualSource();
    const decode = vi.fn(async () => ({ width: 1, height: 1, data: [200, 100, 50, 255] }));
    const store = new IconStore(source, manifest, decode);
    for (let id = 0; id < ICON_LIMITS.active; id++) store.acquire(key(id), () => {});
    const first = store.color(key(100));
    expect(store.color(key(100))).toBe(first);
    store.acquire(key(50), () => {});
    while (pending.length > 0) {
      pending.shift()!.finish();
      await settled();
    }
    expect(reads.slice(-2)).toEqual([path(50), path(100)]);
    expect(await first).toBe("#c86432");
    expect(decode).toHaveBeenCalledOnce();
    // 没有这个图标。
    const absent = store.color(key(101));
    pending.shift()!.finish(null);
    expect(await absent).toBeNull();
  });

  it("换素材包时放弃排队的取色，正在读的也不返回颜色", async () => {
    const { source, pending } = manualSource();
    const store = new IconStore(source, manifest, async () => ({
      width: 1,
      height: 1,
      data: [200, 100, 50, 255],
    }));
    const colors = Array.from({ length: 20 }, (_, id) => store.color(key(id)));
    store.dispose();
    for (const read of pending) read.finish();
    expect(await Promise.all(colors)).toEqual(colors.map(() => null));
    expect(await store.color(key(1))).toBeNull();
    expect(pending).toHaveLength(ICON_LIMITS.active);
  });

  it("任意顺序的显示、移走、读完和换包：数量不超上限，地址不泄漏也不提前释放", async () => {
    const step = fc.oneof(
      { weight: 6, arbitrary: fc.record({ kind: fc.constant("show"), n: fc.nat(400) }) },
      { weight: 5, arbitrary: fc.record({ kind: fc.constant("hide"), n: fc.nat(400) }) },
      { weight: 5, arbitrary: fc.record({ kind: fc.constant("finish"), n: fc.nat(400) }) },
      { weight: 1, arbitrary: fc.record({ kind: fc.constant("many"), n: fc.nat(400) }) },
    );
    await fc.assert(
      fc.asyncProperty(
        fc.array(step, { maxLength: 60, size: "max" }),
        fc.boolean(),
        async (steps, end) => {
          const { source, pending } = manualSource();
          const store = new IconStore(source, manifest);
          const shown: { id: number; release: () => void }[] = [];
          const show = (id: number) =>
            shown.push({ id, release: store.acquire(key(id), () => {}) });
          for (const { kind, n } of steps) {
            if (kind === "show") show(n);
            if (kind === "hide" && shown.length > 0) {
              const [gone] = shown.splice(n % shown.length, 1);
              gone!.release();
              gone!.release(); // 重复归还不能影响其他使用者。
            }
            if (kind === "finish" && pending.length > 0) {
              pending.splice(n % pending.length, 1)[0]!.finish(n % 5 === 0 ? "坏图" : GOOD);
            }
            if (kind === "many") {
              // 一次滚过很多行，读完后全部离开画面。
              const from = shown.length;
              for (let i = 0; i < 260; i++) show(1000 + ((n + i) % 700));
              for (let i = 0; i < 60; i++) {
                for (const read of pending.splice(0)) read.finish();
                await settled();
                if (pending.length === 0) break;
              }
              for (const gone of shown.splice(from)) gone.release();
            }
            await settled();
            expect(pending.length).toBeLessThanOrEqual(ICON_LIMITS.active);
            for (const { id } of shown) {
              const state = store.peek(key(id));
              if (state.status === "ready") expect(live).toContain(state.url);
            }
            expect(live.size).toBeLessThanOrEqual(shown.length + ICON_LIMITS.idle);
          }
          if (end) {
            // 没有换包时，留在画面上的图标最终都读得到结果。
            while (pending.length > 0) {
              pending.shift()!.finish();
              await settled();
            }
            for (const { id } of shown) expect(store.peek(key(id)).status).not.toBe("loading");
          }
          store.dispose();
          expect(live.size).toBe(0);
          for (const read of pending) read.finish();
          await settled();
          for (const { release } of shown) release();
          expect(live.size).toBe(0);
        },
      ),
      { numRuns: 60 },
    );
  }, 60_000);

  it("跨实例切页或换包时，旧在途读取未结束前全局并发总数仍不超过上限，且旧图不写回", async () => {
    let inflight = 0;
    let peak = 0;
    const pending: { pack: string; path: string; finish: (bytes?: BlobPart | null) => void }[] = [];
    const makeSource = (pack: string): AssetPackSource => ({
      read: (p) => {
        inflight++;
        peak = Math.max(peak, inflight);
        return new Promise((done) =>
          pending.push({
            pack,
            path: p,
            finish: (bytes = GOOD) => {
              inflight--;
              done(bytes === null ? null : new Blob([bytes]));
            },
          }),
        );
      },
    });
    leftovers.push(async () => {
      while (pending.length > 0) {
        pending.shift()!.finish(null);
        await settled();
      }
    });

    const first = new IconStore(makeSource("A"), manifest);
    const oldNotified = vi.fn();
    for (let id = 0; id < 10; id++) first.acquire(key(id), oldNotified);
    expect(inflight).toBe(ICON_LIMITS.active);

    // 切页或换包：旧实例 dispose，但其 6 个慢读仍在途。
    first.dispose();
    const second = new IconStore(makeSource("B"), manifest);
    for (let id = 0; id < 10; id++) second.acquire(key(id), () => {});

    expect(inflight).toBeLessThanOrEqual(ICON_LIMITS.active);
    expect(peak).toBeLessThanOrEqual(ICON_LIMITS.active);

    // 逐个完成全部在途读取，验证旧图不写回且新包图标全部就绪。
    while (pending.length > 0) {
      expect(inflight).toBeLessThanOrEqual(ICON_LIMITS.active);
      pending.shift()!.finish();
      await settled();
    }
    expect(peak).toBe(ICON_LIMITS.active);
    expect(oldNotified).not.toHaveBeenCalled();
    for (let id = 0; id < 10; id++) expect(second.peek(key(id)).status).toBe("ready");
    expect(live.size).toBe(10);
    second.dispose();
    expect(live.size).toBe(0);
  });

  it("属性：任意跨实例切页、换包、取色与延迟读完交错，全局并发始终不超过上限且不泄漏地址", async () => {
    const step = fc.oneof(
      { weight: 5, arbitrary: fc.record({ kind: fc.constant("show"), n: fc.nat(30) }) },
      { weight: 3, arbitrary: fc.record({ kind: fc.constant("hide"), n: fc.nat(30) }) },
      { weight: 2, arbitrary: fc.record({ kind: fc.constant("color"), n: fc.nat(30) }) },
      { weight: 4, arbitrary: fc.record({ kind: fc.constant("finish"), n: fc.nat(30) }) },
      { weight: 2, arbitrary: fc.record({ kind: fc.constant("switch"), n: fc.nat(30) }) },
    );
    await fc.assert(
      fc.asyncProperty(fc.array(step, { maxLength: 50, size: "max" }), async (steps) => {
        let inflight = 0;
        let peak = 0;
        const pending: { finish: (bytes?: BlobPart | null) => void }[] = [];
        const makeSource = (): AssetPackSource => ({
          read: () => {
            inflight++;
            peak = Math.max(peak, inflight);
            return new Promise((done) =>
              pending.push({
                finish: (bytes = GOOD) => {
                  inflight--;
                  done(bytes === null ? null : new Blob([bytes]));
                },
              }),
            );
          },
        });
        const decode = async () => ({ width: 1, height: 1, data: [200, 100, 50, 255] });
        let store = new IconStore(makeSource(), manifest, decode);
        let shown: { id: number; release: () => void }[] = [];

        try {
          for (const { kind, n } of steps) {
            if (kind === "show") {
              shown.push({ id: n, release: store.acquire(key(n), () => {}) });
            } else if (kind === "hide" && shown.length > 0) {
              shown.splice(n % shown.length, 1)[0]!.release();
            } else if (kind === "color") {
              void store.color(key(n));
            } else if (kind === "finish" && pending.length > 0) {
              pending.splice(n % pending.length, 1)[0]!.finish(n % 4 === 0 ? null : GOOD);
              await settled();
            } else if (kind === "switch") {
              store.dispose();
              shown = [];
              expect(live.size).toBe(0);
              store = new IconStore(makeSource(), manifest, decode);
            }
            expect(inflight).toBeLessThanOrEqual(ICON_LIMITS.active);
          }

          while (pending.length > 0) {
            expect(inflight).toBeLessThanOrEqual(ICON_LIMITS.active);
            pending.shift()!.finish();
            await settled();
          }
          expect(peak).toBeLessThanOrEqual(ICON_LIMITS.active);
          for (const { id } of shown) expect(store.peek(key(id)).status).not.toBe("loading");
        } finally {
          store.dispose();
          while (pending.length > 0) {
            pending.shift()!.finish(null);
            await settled();
          }
        }
        expect(live.size).toBe(0);
        expect(inflight).toBe(0);
      }),
      { numRuns: 50 },
    );
  });

  it("读取图标时向来源传入 2 MiB 字节上限", async () => {
    const { source, pending, optionsSeen } = manualSource();
    const store = new IconStore(source, manifest);
    store.acquire(key(1), () => {});
    expect(optionsSeen).toEqual([ICON_LIMITS.bytes]);
    pending.shift()!.finish();
    await settled();
    store.dispose();
  });

  it("海量缺图滑过后，负缓存按最久未用淘汰并保持有界", async () => {
    const reads: string[] = [];
    const source: AssetPackSource = {
      read: async (p) => {
        reads.push(p);
        return null;
      },
    };
    const store = new IconStore(source, manifest);
    const total = ICON_LIMITS.missing + 20;
    for (let id = 0; id < total; id++) {
      const release = store.acquire(key(id), () => {});
      await settled();
      release();
    }
    expect(reads).toHaveLength(total);

    // 最新的缺图仍在负缓存里，不再重读。
    const newest = store.acquire(key(total - 1), () => {});
    await settled();
    newest();
    expect(reads).toHaveLength(total);

    // 最早离开画面的缺图已被淘汰，再次显示会重新读取。
    const oldest = store.acquire(key(0), () => {});
    await settled();
    oldest();
    expect(reads).toHaveLength(total + 1);
    store.dispose();
  });

  it("属性：任意缺图访问序列下，离屏负缓存命中严格等价于最近 missing 条 LRU", async () => {
    const total = ICON_LIMITS.missing + 60;
    await fc.assert(
      fc.asyncProperty(
        fc.array(fc.nat(total - 1), { minLength: 10, maxLength: 520 }),
        async (ids) => {
          const reads: string[] = [];
          const store = new IconStore(
            {
              read: async (p) => {
                reads.push(p);
                return null;
              },
            },
            manifest,
          );
          const lru = new Set<number>();
          let expectedReads = 0;
          for (const id of ids) {
            const cached = lru.has(id);
            if (!cached) expectedReads++;
            const release = store.acquire(key(id), () => {});
            if (!cached) await settled();
            release();
            lru.delete(id);
            lru.add(id);
            while (lru.size > ICON_LIMITS.missing) {
              lru.delete(lru.values().next().value!);
            }
          }
          expect(reads).toHaveLength(expectedReads);
          store.dispose();
        },
      ),
      { numRuns: 10 },
    );
  });

  it("取色在解码等待期间离页 dispose，解码完成后不再执行取色计算且返回 null", async () => {
    let finishDecode = () => {};
    let touchedPixels = false;
    const decode = () =>
      new Promise<{ width: number; height: number; data: ArrayLike<number> }>((done) => {
        finishDecode = () =>
          done({
            width: 1,
            height: 1,
            get data() {
              touchedPixels = true;
              return [200, 100, 50, 255];
            },
          });
      });
    const store = new IconStore(memoryPack({ [path(1)]: GOOD }).source, manifest, decode);
    const result = store.color(key(1));
    await settled();
    // 此时 read 已完成、decode 正在进行中；立即离页 dispose。
    store.dispose();
    finishDecode();
    expect(await result).toBeNull();
    expect(touchedPixels).toBe(false);
  });
});
