import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { arrange, other } from "./layout";
import type { Box, Lead, Size, StageLayout } from "./layout";
import { playPaste, playSlide, playSwap } from "./motion";

interface Played {
  readonly element: Element;
  readonly frames: Keyframe[];
  readonly duration: number;
  finish: () => void;
  stopped: boolean;
}
let played: Played[] = [];
let calm = false;

/** jsdom 没有动画。记下每一段，由测试决定何时播完；取消时和浏览器一样，`finished` 不会兑现。 */
beforeEach(() => {
  vi.useFakeTimers();
  [played, calm] = [[], false];
  vi.stubGlobal("matchMedia", () => ({ matches: calm }));
  Object.defineProperty(Element.prototype, "animate", {
    configurable: true,
    value(this: Element, frames: Keyframe[], { duration }: { duration: number }) {
      const { promise: finished, resolve: finish, reject } = Promise.withResolvers<void>();
      const one: Played = { element: this, frames, duration, finish, stopped: false };
      played.push(one);
      const cancel = () => {
        one.stopped = true;
        reject(new DOMException("取消了", "AbortError"));
      };
      return { finished, cancel };
    },
  });
});
afterEach(() => {
  Reflect.deleteProperty(Element.prototype, "animate");
  vi.useRealTimers();
  vi.unstubAllGlobals();
  document.body.replaceChildren();
});

const knocks = () => document.querySelectorAll(".pl-app-knock").length;
/** 播完全部动画，包括播的途中新冒出来的。 */
async function finish() {
  await vi.advanceTimersByTimeAsync(1000);
  for (const one of played) one.finish();
  await vi.advanceTimersByTimeAsync(0);
}

/** 舞台和两张画面。`only` 是还没连上采集卡时，只有岛的那一种。 */
function build(only?: Lead) {
  const stage = document.body.appendChild(document.createElement("div"));
  const cards: Partial<Record<Lead, HTMLElement>> = {};
  for (const id of ["island", "game"] as const) {
    if (only && only !== id) continue;
    const card = stage.appendChild(document.createElement("section"));
    card.append(Object.assign(document.createElement("div"), { innerHTML: '<i data-stamp=""></i>' }));
    cards[id] = card;
  }
  return { stage, cards };
}
function swap(size: Size, lead: Lead, only?: Lead) {
  const { stage, cards } = build(only);
  const [before, after] = [arrange(size, other(lead)), arrange(size, lead)];
  const done = vi.fn();
  const cancel = playSwap(stage, cards, lead, before, after, done);
  const of = (id: Lead) => played.find(({ element }) => element === cards[id])!;
  return { stage, cards, before, after, done, cancel, of };
}

/** 套用 `transform` 之后，左上角在 (0, 0) 的画面落在哪里。变换的原点是左上角，见 stage.css。 */
function place(transform: string, { width, height }: Size): Box & { turn: number } {
  let [a, b, c, d, e, f] = [1, 0, 0, 1, 0, 0];
  for (const [, name, args] of transform.matchAll(/(\w+)\(([^)]*)\)/g)) {
    const [x = 0, y = x] = args!.split(",").map(Number.parseFloat);
    if (name === "translate") [e, f] = [e + a * x + c * y, f + b * x + d * y];
    else if (name === "scale") [a, b, c, d] = [a * x, b * x, c * y, d * y];
    else {
      expect(name).toBe("rotate");
      const [cos, sin] = [Math.cos((x * Math.PI) / 180), Math.sin((x * Math.PI) / 180)];
      [a, b, c, d] = [a * cos + c * sin, b * cos + d * sin, c * cos - a * sin, d * cos - b * sin];
    }
  }
  return { x: e, y: f, width: Math.hypot(a, b) * width, height: Math.hypot(c, d) * height, turn: Math.atan2(b, a) };
}
/** 某一刻画面在哪里。只问写了位置的那几帧。 */
const at = ({ frames }: Played, index: number, size: Size) => place(frames.at(index)!.transform as string, size);
function same(got: Box & { turn: number }, box: Box) {
  expect(got.turn).toBeCloseTo(0, 6);
  for (const key of ["x", "y", "width", "height"] as const) expect(Math.abs(got[key] - box[key])).toBeLessThan(0.5);
}

const SIZES: Size[] = [
  [1280, 800],
  [420, 520],
  [860, 640],
  [700, 1200],
  [2560, 1080],
].map(([width, height]) => ({ width: width!, height: height! }));
const swaps = SIZES.flatMap((size) => (["game", "island"] as const).map((lead) => [size.width, size.height, lead] as const));

describe("互换", () => {
  it.each(swaps)("%i×%i，换成 %s：从互换前的位置出发，停在互换后的位置，两头都不跳", (width, height, lead) => {
    const { cards, before, after, of } = swap({ width, height }, lead);
    const [up, down] = [of(lead), of(other(lead))];
    const stays = (layout: StageLayout, id: Lead) => layout.full[id];
    // 长大的那张：从小图长到铺满。
    same(at(up, 0, stays(before, lead)), before.card);
    same(at(up, -1, stays(after, lead)), after.full[lead]);
    // 原来的主角：先原地不动，最后贴成小图。
    same(at(down, 0, stays(before, other(lead))), before.full[other(lead)]);
    same(at(down, -1, stays(after, other(lead))), after.card);
    // 小图的白边随之交接：长大的那张淡掉，贴下来的那张露出来。
    const rims = [lead, other(lead)].map((id) => played.find(({ element }) => element === cards[id]!.querySelector("[data-stamp]"))!);
    expect(rims.map(({ frames }) => [frames.at(0)!.opacity, frames.at(-1)!.opacity])).toEqual([[1, 0], [0, 1]]);
  });

  it("新主角长满之前，原来的主角一直垫在它下面；长满了才拿到最上面贴下来", () => {
    const { of } = swap(SIZES[0]!, "game");
    const [up, down] = [of("game"), of("island")];
    const layers = (one: Played) => one.frames.map(({ zIndex, offset }) => [offset, zIndex]);
    const start = up.duration / down.duration;
    expect(new Set(layers(up).map(([, z]) => z))).toEqual(new Set([4]));
    expect(layers(down).filter(([offset]) => (offset as number) < start)).toEqual([[0, 1]]);
    // 同一时刻有两帧：前一帧还在下面，后一帧已经拿起来了。
    expect(layers(down).filter(([offset]) => offset === start)).toEqual([[start, 1], [start, 5]]);
    expect(layers(down).filter(([offset]) => (offset as number) > start).every(([, z]) => z === 5)).toBe(true);
    // 贴下来之前看不出它变过。
    expect(down.frames.filter(({ zIndex }) => zIndex === 1).every(({ opacity }) => opacity === 1)).toBe(true);
  });

  it("全部播完才算换好，只说一次；贴住时弹出的短线自己收走", async () => {
    const { done } = swap(SIZES[0]!, "game");
    const [last, ...rest] = [...played];
    await vi.advanceTimersByTimeAsync(600);
    expect(knocks()).toBe(1);
    for (const one of rest) one.finish();
    await vi.advanceTimersByTimeAsync(0);
    expect(done).not.toHaveBeenCalled();
    last!.finish();
    await finish();
    expect(done).toHaveBeenCalledOnce();
    expect(knocks()).toBe(0);
  });

  it("中途打断：全都停下，不算换好，也不会过一会儿凭空弹出短线", async () => {
    const { done, cancel } = swap(SIZES[0]!, "game");
    await vi.advanceTimersByTimeAsync(100);
    cancel();
    expect(played.map(({ stopped }) => stopped)).toEqual([true, true, true, true]);
    await vi.advanceTimersByTimeAsync(1000);
    expect(done).not.toHaveBeenCalled();
    expect(knocks()).toBe(0);
  });

  it("还没连采集卡，只有岛：不用等画面长出来，直接贴成小图；换回来时从小图长到铺满", async () => {
    const away = swap(SIZES[0]!, "game", "island");
    const down = away.of("island");
    expect(down.duration).toBeLessThan(swap(SIZES[0]!, "game").of("island").duration);
    same(at(down, -1, away.after.full.island), away.after.card);
    await finish();
    expect(away.done).toHaveBeenCalledOnce();

    played = [];
    const back = swap(SIZES[0]!, "island", "island");
    same(at(back.of("island"), 0, back.before.full.island), back.before.card);
    same(at(back.of("island"), -1, back.after.full.island), back.after.full.island);
    await finish();
    expect(back.done).toHaveBeenCalledOnce();
  });
});

describe("小图", () => {
  it.each(SIZES.map((size) => [size.width, size.height]))("%i×%i：画面第一次出现，贴到留好的位置上", async (width, height) => {
    const { cards } = build();
    const layout = arrange({ width: width!, height: height! }, "island");
    playPaste(cards.game!, layout, layout.scales.game);
    same(at(played[0]!, -1, layout.full.game), layout.card);
    await finish();
    expect(knocks()).toBe(0);
  });

  it("收起和拿出时，从原来的位置滑到现在的位置", () => {
    const { cards } = build();
    playSlide(cards.game!, -90);
    expect(played[0]!.frames.map(({ translate }) => translate)).toEqual(["-90px 0", "0 0"]);
  });
});

it("系统设了减少动态效果，或者不支持动画时，直接换好，什么都不动", () => {
  const all = () => {
    const { cards, done } = swap(SIZES[0]!, "game");
    const layout = arrange(SIZES[0]!, "island");
    playPaste(cards.game!, layout, layout.scales.game);
    playSlide(cards.game!, 90);
    return done;
  };
  calm = true;
  expect(all()).toHaveBeenCalledOnce();
  expect(played).toEqual([]);
  calm = false;
  Reflect.deleteProperty(Element.prototype, "animate");
  expect(all()).toHaveBeenCalledOnce();
  vi.advanceTimersByTime(1000);
  expect(knocks()).toBe(0);
});
