// @vitest-environment jsdom
import * as fc from "fast-check";
import { BoxGeometry, Color, MeshBasicMaterial, type WebGLRenderer } from "three";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { Placeable } from "../src/core";
import type { Looks } from "../src/render/Looks";
import { Portraits } from "../src/render/Portraits";
import { createStage } from "../src/render/world/stage";

/** 正在用的图片地址，以及各自画的是哪件物件的第几版外观。 */
let live = new Map<string, string>();
/** 画布上现在画着什么。 */
let drawn = "";
/** 等着转成图片的，由测试决定何时完成。 */
let encoding: { content: string; done: BlobCallback }[] = [];

beforeEach(() => {
  live = new Map();
  encoding = [];
  let next = 0;
  vi.stubGlobal(
    "URL",
    class extends URL {
      static override createObjectURL(blob: Blob) {
        const url = `blob:${next++}`;
        live.set(url, blob.type);
        return url;
      }
      static override revokeObjectURL(url: string) {
        expect(live.delete(url)).toBe(true);
      }
    },
  );
  const { prototype } = HTMLCanvasElement;
  vi.spyOn(prototype, "getContext").mockReturnValue({ clearRect() {}, drawImage() {} } as never);
  // 桌面端的内容安全策略不加载 data: 图片，画面上会变成碎图。
  vi.spyOn(prototype, "toDataURL").mockImplementation(() => `data:image/png,${drawn}`);
  vi.spyOn(prototype, "toBlob").mockImplementation((done) => {
    encoding.push({ content: drawn, done });
  });
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const item = (id: number) => ({ id: `${id}` }) as Placeable;

function setup() {
  const version = new Map<string, number>();
  const now = (id: string) => `${id}@${version.get(id) ?? 0}`;
  const look = {
    parts: [{ geometry: new BoxGeometry(), material: new MeshBasicMaterial() }],
    color: new Color(),
    accent: new Color(),
    skin: 0,
  };
  const looks = {
    of: ({ id }: Placeable) => {
      drawn = now(id);
      return look;
    },
  } as unknown as Looks;
  const canvas = document.createElement("canvas");
  Object.assign(canvas, { width: 800, height: 600 });
  const renderer = {
    domElement: canvas,
    shadowMap: { needsUpdate: false },
    getPixelRatio: () => 1,
    setViewport() {},
    setScissor() {},
    setScissorTest() {},
    setClearAlpha() {},
    render() {},
  } as unknown as WebGLRenderer;
  let wanted = false;
  const portraits = new Portraits(looks, createStage(), () => {
    wanted = true;
  });
  const frame = () => {
    if (!wanted) return false;
    wanted = false;
    portraits.draw(renderer);
    return true;
  };
  const encode = (i: number, ok = true) => {
    const [job] = encoding.splice(i % Math.max(1, encoding.length), 1);
    job?.done(ok ? new Blob([], { type: job.content }) : null);
  };
  const settle = () => {
    while (frame() || encoding.length > 0) while (encoding.length > 0) encode(0);
  };
  const relook = (ids?: string[]) => {
    for (const id of ids ?? Array.from({ length: 1000 }, (_, i) => `${i}`))
      version.set(id, (version.get(id) ?? 0) + 1);
    portraits.refresh(ids && new Set(ids));
  };
  return { portraits, now, frame, encode, settle, relook };
}

it("缩略图总是能加载的最新样子，不用的图片都释放", async () => {
  const id = fc.nat(7);
  await fc.assert(
    fc.property(
      fc.array(
        fc.oneof(
          fc.record({ do: fc.constant("show" as const), id }),
          fc.record({ do: fc.constant("hide" as const), nth: fc.nat(20) }),
          fc.record({ do: fc.constant("frame" as const) }),
          fc.record({ do: fc.constant("encode" as const), nth: fc.nat(20) }),
          fc.record({ do: fc.constant("relook" as const), ids: fc.option(fc.uniqueArray(id), { nil: undefined }) }),
        ),
        { maxLength: 60 },
      ),
      (steps) => {
        live.clear();
        encoding = [];
        const { portraits, now, frame, encode, settle, relook } = setup();
        const shown: { id: string; told: () => number; hide: () => void }[] = [];
        const check = () => {
          for (let i = 0; i < 8; i++) {
            const url = portraits.peek(`${i}`);
            if (url === null) continue;
            expect(url).toMatch(/^blob:/);
            expect(live.get(url)).toBe(now(`${i}`));
          }
          expect(live.size).toBeLessThanOrEqual(8);
        };
        for (const step of steps) {
          if (step.do === "show") {
            const notify = vi.fn();
            shown.push({
              id: `${step.id}`,
              told: () => notify.mock.calls.length,
              hide: portraits.acquire(item(step.id), notify),
            });
          } else if (step.do === "hide") shown.splice(step.nth % Math.max(1, shown.length), 1)[0]?.hide();
          else if (step.do === "frame") frame();
          else if (step.do === "encode") encode(step.nth);
          else relook(step.ids?.map(String));
          check();
        }
        settle();
        check();
        // 正在显示的最终都有图。
        for (const { id } of shown) expect(portraits.peek(id)).not.toBeNull();
        // 换了外观以后，正在显示的会得到通知。
        const before = shown.map((s) => s.told());
        relook();
        settle();
        shown.forEach((s, i) => expect(s.told()).toBeGreaterThan(before[i]!));
        relook();
        frame();
        portraits.dispose();
        settle();
        expect(live.size).toBe(0);
      },
    ),
    { numRuns: 300 },
  );
});

it("滚过很长的列表，只留最近用过的 300 张", () => {
  const { portraits, settle } = setup();
  const visit = (i: number) => {
    const hide = portraits.acquire(item(i), () => {});
    settle();
    hide();
  };
  for (let i = 0; i < 400; i++) {
    visit(i);
    // 第 0 件一直有人回来看。
    if (i % 50 === 0) visit(0);
  }
  expect(live.size).toBe(300);
  expect(portraits.peek("0")).not.toBeNull();
  expect(portraits.peek("1")).toBeNull();
  expect(portraits.peek("399")).not.toBeNull();
});

it("图片转换失败时不反复重试", () => {
  const { portraits, frame, encode } = setup();
  const notify = vi.fn();
  portraits.acquire(item(1), notify);
  expect(frame()).toBe(true);
  encode(0, false);
  expect(frame()).toBe(false);
  expect(portraits.peek("1")).toBeNull();
  expect(notify).not.toHaveBeenCalled();
});
