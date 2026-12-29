import { emit } from "@tauri-apps/api/event";
import { act, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Lead } from "../stage/layout";
import { FakeBackend } from "../test/backend";
import { closeLetter, isolate, launch, lead, letter, openLetter, stopButton, swap, ticket } from "../test/desktop";
import type { CaptureView, SourceGroup, SourceKind } from "./types";

const GROUPS: SourceGroup[] = [
  { kind: "obsWindow", items: [{ id: 1, name: "窗口投影（秘密场景）" }], failed: false },
  { kind: "mediaFoundation", items: [{ id: 3, name: "秘密采集卡" }], failed: false },
  { kind: "directShow", items: [], failed: true },
  { kind: "testPattern", items: [{ id: 2, name: "" }], failed: false },
];

interface Asked {
  readonly at: number;
  readonly generation: number;
  readonly after: number;
  readonly edge: number;
  readonly reply: (data: ArrayBuffer) => void;
  readonly fail: (error: unknown) => void;
}

/** 按 Rust 端的约定回应采集命令。取画面的请求留在 `asked` 里，由测试决定何时答复。 */
class Backend extends FakeBackend {
  view: CaptureView = { version: 1, generation: 0, phase: "idle", source: null, error: null, unreleased: false };
  groups = GROUPS;
  readonly started: unknown[] = [];
  stops = 0;
  readonly asked: Asked[] = [];

  constructor() {
    super();
    this.replies.capture_state = () => this.view;
    this.replies.capture_sources = () => this.groups;
    this.replies.capture_start = ({ source }) => {
      this.started.push(source);
      const { kind } = this.groups.find(({ items }) => items.some(({ id }) => id === source))!;
      return this.#change({ phase: "opening", source: kind, generation: this.view.generation + 1, error: null });
    };
    this.replies.capture_stop = () => void this.stops++;
    this.replies.capture_frame = (args) =>
      new Promise((reply, fail) => this.asked.push({ ...args, at: performance.now(), reply, fail } as Asked));
  }

  async pushCapture(patch: Partial<CaptureView>): Promise<void> {
    await act(() => emit("capture", this.#change(patch)));
    await settle();
  }
  live(source: SourceKind = "obsWindow"): Promise<void> {
    return this.pushCapture({ phase: "live", source, generation: this.view.generation + 1, error: null });
  }
  #change(patch: Partial<CaptureView>): CaptureView {
    return (this.view = { ...this.view, ...patch, version: this.view.version + 1 });
  }
}

let backend: Backend;
/** 画布此刻怎么样：能画、取不到 2D 上下文、一画就抛错。 */
let paint: "ok" | "noContext" | "throws";
let drawn = 0;
let cleared = 0;
let decoded = 0;
/** 解出来还没释放的图。 */
const bitmaps = new Set<unknown>();
function bitmap(): ImageBitmap {
  const picture = { close: () => void bitmaps.delete(picture) };
  bitmaps.add(picture);
  decoded++;
  return picture as never;
}

// 收尾按登记的相反顺序执行：先拆掉界面，再换回真的时钟。
afterEach(() => void vi.useRealTimers());
isolate();
beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval", "performance"] });
  paint = "ok";
  drawn = cleared = decoded = 0;
  bitmaps.clear();
  vi.stubGlobal("createImageBitmap", async () => bitmap());
  const context = {
    clearRect: () => void cleared++,
    drawImage: (picture: unknown) => {
      if (paint === "throws" || !bitmaps.has(picture)) throw new Error("没有画成");
      drawn++;
    },
  };
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(function (this: HTMLCanvasElement) {
    return (this.ariaLabel === "主机画面" && paint !== "noContext" ? context : null) as never;
  });
  // jsdom 不排版。画布和它所在的那张纸一样宽，宽度写在样式里。
  vi.spyOn(HTMLCanvasElement.prototype, "clientWidth", "get").mockImplementation(function (this: HTMLCanvasElement) {
    return parseFloat(this.closest<HTMLElement>(".pl-app-card")?.style.width ?? "0");
  });
  backend = new Backend();
});

const EMPTY = new ArrayBuffer(0);
/** `age`：交出来时画面已有多旧，毫秒。 */
function frame(seq: number, age = 5, width = 1280, height = 720): ArrayBuffer {
  const data = new Uint8Array(20);
  new Uint32Array(data.buffer, 0, 4).set([seq, age, width, height]);
  return data.buffer;
}

const settle = () => act(() => vi.advanceTimersByTimeAsync(0));
/** 时钟走一段。分成小步，界面才会在途中更新；`look` 在每一步之后看一眼。 */
async function pass(ms: number, look?: () => void): Promise<void> {
  for (let left = ms; left > 0; left -= 50) {
    await act(() => vi.advanceTimersByTimeAsync(Math.min(left, 50)));
    look?.();
  }
}
/** 点击和按键自己也要等定时器，所以边等边让时钟走，一次几毫秒。 */
async function finish(work: Promise<unknown>): Promise<void> {
  let busy = true;
  const done = () => void (busy = false);
  work.then(done, done);
  while (busy) await vi.advanceTimersByTimeAsync(1);
  await work;
  await settle();
}
const click = (name: string | RegExp) => finish(userEvent.click(screen.getByRole("button", { name })));
const requests = () => backend.asked.length;
const answered = new WeakSet<Asked>();
function answer(data: ArrayBuffer, request = backend.asked.at(-1)!): Promise<void> {
  // 同一个请求答复第二次不起作用，后面的断言就什么也没验证。
  expect(answered.has(request), "这个请求已经答复过").toBe(false);
  answered.add(request);
  return act(async () => {
    request.reply(data);
    await vi.advanceTimersByTimeAsync(0);
  });
}

const LEADS = [["缩成小图时", "island"], ["做主角时", "game"]] as const;
async function show(who: Lead = "island"): Promise<void> {
  launch();
  // 岛的编辑器是另外载入的，等它来了再开始，不让它半路插进来。
  await act(() => vi.dynamicImportSettled());
  if (who !== lead()) await finish(swap());
  expect(lead()).toBe(who);
}
/** 手柄开着，键盘归主机：这时把旧画面当成实时的，后果最重。 */
async function operate(who: Lead): Promise<void> {
  await show(who);
  await backend.ready();
  await backend.pushPad({ open: true, grab: "keys" });
}
/** 正看着画面操作主机。 */
async function play(who: Lead = "island"): Promise<void> {
  await operate(who);
  await backend.live();
  await answer(frame(1));
  await pass(250);
  expectLive();
}

const canvas = () => screen.getByLabelText<HTMLCanvasElement>("主机画面");
const game = () => within(screen.getByRole("region", { name: "游戏画面" }));
/** 盖在画面上的说明。 */
const cover = () => game().getByRole("status");
/** 票签上写的情况。 */
const state = () => ticket("picture").querySelector("small")!.textContent;
/** 整枚票签，连同邮戳和圈里的字。 */
const whole = () => ticket("picture").parentElement!;
/** 游戏做主角时，画面底下那行字和键位。 */
const foot = () => document.querySelector(".pl-app-foot")?.textContent ?? null;
const NORMAL = /正在采集|实时|帧\/秒|键盘归主机/;

function expectLive(): void {
  expect(canvas().hasAttribute("data-stale")).toBe(false);
  expect(cover().textContent).toBe("");
  expect(state()).toBe("正在采集");
  if (lead() === "game") expect(foot()).toMatch(/^键盘归主机/);
  else expect(game().getByText("帧/秒")).toBeTruthy();
}
/** 画面、票签、底下那行字都说停了，没有一处还说正常。`title`：画面上的说明。 */
function expectStopped(title = "画面已停"): void {
  expect(canvas().hasAttribute("data-stale")).toBe(true);
  expect(within(cover()).getByText(title)).toBeTruthy();
  expect(state()).toBe("画面已停");
  expect(foot()).toBe(lead() === "game" ? "画面已停，先不要继续操作。" : null);
  expect(document.body.textContent).not.toMatch(NORMAL);
}

/** 套上真正的样式再看。jsdom 算样式很慢，平时不套。 */
function styled<T>(look: () => T): T {
  const files = ["src/stage/stage.css", "src/desk/desk.css", "../../packages/island-editor/src/paper/paper.css"];
  const style = document.createElement("style");
  style.textContent = files.map((file) => readFileSync(file, "utf8")).join("\n");
  document.head.append(style);
  const result = look();
  style.remove();
  return result;
}
const dimmed = () => styled(() => getComputedStyle(canvas()).filter) !== "none";
/** 屏幕上真能看到的字。有些字收成了一点，只留给读屏软件。 */
const seen = (node: Node) => styled(() => visible(node));
function visible(node: Node): string {
  if (!(node instanceof Element)) return node.textContent ?? "";
  const { display, visibility, clipPath } = getComputedStyle(node);
  if (display === "none" || visibility === "hidden" || clipPath === "inset(50%)") return "";
  return [...node.childNodes].map(visible).join("");
}

describe("选来源", () => {
  it("不自动开始，点了来源才开始；窗口标题和设备名只出现在来源列表里", async () => {
    await show();
    expect(state()).toBe("未连接");
    await finish(openLetter("picture"));
    const source = screen.getByRole<HTMLButtonElement>("button", { name: /窗口投影（秘密场景）/ });
    expect(source.disabled).toBe(false);
    // 名字太长写不下时，全名在提示里。
    expect(source.title).toMatch(/窗口投影（秘密场景）$/);
    expect(screen.getByText(/没能列出采集卡/)).toBeTruthy();
    await pass(1000);
    expect(backend.started).toEqual([]);
    expect(requests()).toBe(0);
    await finish(userEvent.click(source));
    expect(backend.started).toEqual([1]);
    expect(state()).toBe("正在打开");
    await backend.pushCapture({ phase: "live" });
    await answer(frame(1));
    await pass(250);
    expectLive();
    expect(document.documentElement.outerHTML).not.toContain("秘密");
    expect(JSON.stringify({ ...localStorage })).not.toContain("秘密");
  });

  it.each(LEADS)("游戏画面%s，点空着的贴邮票处也能选来源", async (_, who) => {
    await show(who);
    await click(/贴邮票处/);
    expect(within(letter()!).getByRole("button", { name: /彩条测试画面/ })).toBeTruthy();
    expect(backend.started).toEqual([]);
  });

  it("打开过程中就能停止；停止过程中不能再点，停好了才重新列出来源", async () => {
    await show();
    await finish(openLetter("picture"));
    await click(/秘密采集卡/);
    const stop = () => screen.getByRole<HTMLButtonElement>("button", { name: "停止采集" });
    const sources = () => screen.queryAllByRole("button", { name: /窗口投影|秘密采集卡|彩条|刷新来源/ });
    expect(within(letter()!).getByText("正在打开")).toBeTruthy();
    expect(stop().disabled).toBe(false);
    expect(sources()).toEqual([]);
    await finish(userEvent.click(stop()));
    expect(backend.stops).toBe(1);

    await backend.pushCapture({ phase: "stopping" });
    expect(state()).toBe("正在停止");
    expect(within(letter()!).getByText("正在停止")).toBeTruthy();
    expect(stop().disabled).toBe(true);
    expect(sources()).toEqual([]);
    // 刚按过的按钮停用时，浏览器会收走它的焦点，jsdom 不会，这里替它报告。
    act(() => void stop().dispatchEvent(new FocusEvent("focusout", { bubbles: true })));
    expect(document.activeElement).toBe(letter());

    await backend.pushCapture({ phase: "idle" });
    expect(document.activeElement).toBe(letter());
    expect(state()).toBe("未连接");
    expect(screen.queryByRole("button", { name: "停止采集" })).toBeNull();
    expect(sources()).toHaveLength(4);
    expect(backend.started).toEqual([3]);
  });

  it("失败后说明原因，可以重新选", async () => {
    await show();
    await finish(openLetter("picture"));
    await click(/秘密采集卡/);
    await backend.pushCapture({ phase: "failed", error: "capture_device_unavailable" });
    expect(state()).toBe("已中断");
    expect(within(letter()!).getByRole("alert").textContent).toMatch(/采集卡没有打开.*再选 OBS 窗口/);
    await click(/窗口投影/);
    expect(backend.started).toEqual([3, 1]);
    expect(state()).toBe("正在打开");
    expect(screen.queryByText(/采集卡没有打开/)).toBeNull();
  });

  it("没能开始时说明原因，刷新后可以重新选", async () => {
    await show();
    await finish(openLetter("picture"));
    const start = backend.replies.capture_start!;
    backend.replies.capture_start = () => {
      throw "source_outdated";
    };
    await click(/窗口投影/);
    expect(state()).toBe("未连接");
    expect(within(letter()!).getByRole("alert").textContent).toMatch(/来源列表已经变化.*刷新来源/);
    backend.replies.capture_start = start;
    await click("刷新来源");
    expect(within(letter()!).queryByRole("alert")).toBeNull();
    await click(/窗口投影/);
    expect(backend.started).toEqual([1]);
  });

  it("一个来源也没列出来时说明原因，不会一直写着「正在查找」；再刷新就能选", async () => {
    const list = backend.replies.capture_sources!;
    backend.replies.capture_sources = () => {
      throw "internal";
    };
    await show();
    await finish(openLetter("picture"));
    expect(within(letter()!).getByRole("alert")).toBeTruthy();
    expect(letter()!.textContent).not.toContain("正在查找");
    expect(letter()!.textContent).toContain("没有列出来源");
    backend.replies.capture_sources = list;
    await click("刷新来源");
    expect(within(letter()!).queryByRole("alert")).toBeNull();
    expect(letter()!.textContent).not.toContain("没有列出来源");
    expect(screen.getByRole<HTMLButtonElement>("button", { name: /窗口投影/ }).disabled).toBe(false);
  });

  it("正在查找来源时不能选旧的，也不能再查一次；查完才能选", async () => {
    await show();
    await finish(openLetter("picture"));
    let asked = 0;
    let done!: (groups: SourceGroup[]) => void;
    backend.replies.capture_sources = () => (asked++, new Promise((resolve) => (done = resolve)));
    const again = within(letter()!).getByRole<HTMLButtonElement>("button", { name: "刷新来源" });
    const source = screen.getByRole<HTMLButtonElement>("button", { name: /窗口投影/ });
    await finish(userEvent.click(again));
    expect(again.textContent).toBe("正在查找…");
    expect([again.disabled, source.disabled]).toEqual([true, true]);
    await finish(userEvent.click(again));
    await finish(userEvent.click(source));
    expect(asked).toBe(1);
    expect(backend.started).toEqual([]);
    await act(async () => done(GROUPS));
    expect([again.disabled, screen.getByRole<HTMLButtonElement>("button", { name: /窗口投影/ }).disabled]).toEqual([false, false]);
  });

  it("第一次没能开始，再选时开始了又中断，说的是这一次的原因", async () => {
    await show();
    await finish(openLetter("picture"));
    const start = backend.replies.capture_start!;
    backend.replies.capture_start = () => {
      throw "source_outdated";
    };
    await click(/秘密采集卡/);
    expect(within(letter()!).getByRole("alert").textContent).toMatch(/来源列表已经变化/);
    backend.replies.capture_start = start;
    await click(/秘密采集卡/);
    await backend.pushCapture({ phase: "failed", error: "capture_device_unavailable" });
    expect(within(letter()!).getByRole("alert").textContent).toMatch(/采集卡没有打开/);
  });

  it("没找到投影窗口时说明怎么开；找到了就提醒 OBS 占着采集卡时选它", async () => {
    const listed = GROUPS.map((group) => ({ ...group, failed: false }));
    backend.groups = listed.map((group) => (group.kind === "obsWindow" ? { ...group, items: [] } : group));
    await show();
    await finish(openLetter("picture"));
    const advice = () => within(letter()!).getAllByRole("status").at(-1)!.textContent;
    expect(advice()).toMatch(/没有找到 OBS 投影窗口.*选「窗口投影」/);
    backend.groups = listed;
    await click("刷新来源");
    expect(advice()).toBe("OBS 正在使用采集卡时，请选 OBS 窗口。");
  });

  it("中断以后信纸封面也写已中断，不像从来没有连过", async () => {
    await show();
    await finish(openLetter("picture"));
    await click(/秘密采集卡/);
    await backend.pushCapture({ phase: "failed", error: "frames_stopped" });
    expect(within(letter()!).getByText("已中断")).toBeTruthy();
    expect(within(letter()!).queryByText(/连上采集卡，就能看到/)).toBeNull();
  });

  it("查不到投影窗口属于哪个程序时，说明要用相同权限运行", async () => {
    const listed = (group: SourceGroup): SourceGroup => ({ ...group, failed: false });
    backend.groups = [{ kind: "obsWindow", items: [], failed: true }, ...GROUPS.slice(1).map(listed)];
    await show();
    await finish(openLetter("picture"));
    const hint = screen.getByText(/以相同权限运行/);
    expect(hint.textContent).not.toMatch(/没能列出/);
    // 采集卡也没列出时，两件事都要说。
    backend.groups = [backend.groups[0]!, { kind: "mediaFoundation", items: [], failed: true }];
    await click("刷新来源");
    expect(hint.textContent).toMatch(/以相同权限运行.*没能列出采集卡（Media Foundation）/);
  });
});

/** 会动到画面这张纸、但不该动到采集的操作。 */
const MOVES: readonly (readonly [string, () => Promise<unknown>])[] = [
  ["换成主角", swap],
  ["换回小图", swap],
  ["收起小图", () => userEvent.click(screen.getByRole("button", { name: "收起游戏画面的小图" }))],
  ["拿出小图", () => userEvent.click(screen.getByRole("button", { name: "拿出游戏画面的小图" }))],
  ["抽出信纸", () => openLetter("picture")],
  ["换一张信纸", () => openLetter("plan")],
  ["收起信纸", closeLetter],
];

describe("取画面", () => {
  it("同一时刻只请求一帧，画完才取下一帧", async () => {
    await show();
    await backend.live();
    expect(requests()).toBe(1);
    await pass(100);
    expect(requests()).toBe(1);
    await answer(frame(7));
    expect(requests()).toBe(2);
    expect(backend.asked[1]!.after).toBe(7);
    expect(drawn).toBe(1);
    // 重复或更旧的画面不画。
    for (const seq of [7, 6]) {
      await answer(frame(seq));
      await pass(150);
      expect(backend.asked.at(-1)!.after).toBe(7);
      expect(drawn).toBe(1);
    }
    expect(requests()).toBe(4);
    // 每张画面用完就释放，不等垃圾回收。
    expect(decoded).toBe(1);
    expect(bitmaps.size).toBe(0);
  });

  it.each<[string, () => ArrayBuffer]>([
    ["立刻答复没有画面", () => EMPTY],
    [
      "出错",
      () => {
        throw "broken";
      },
    ],
  ])("%s时隔一会儿再问，不空转", async (_, respond) => {
    let asks = 0;
    backend.replies.capture_frame = async () => {
      asks++;
      await new Promise((done) => setTimeout(done, 1));
      return respond();
    };
    await show();
    await backend.live();
    expect(asks).toBe(1);
    await pass(400);
    expect(asks).toBeLessThanOrEqual(5);
    await pass(200);
    expect(asks).toBeGreaterThan(1);
  });

  it("互换、收起小图、开关信纸都不打断采集，序号接着走", async () => {
    await play();
    const picture = canvas();
    const wiped = cleared;
    let seq = 1;
    for (const [what, move] of MOVES) {
      await finish(move());
      await pass(100);
      expect(requests(), what).toBe(seq + 1);
      expect(backend.asked.at(-1), what).toMatchObject({ generation: 1, after: seq });
      expectLive();
      await answer(frame(++seq));
      expect(drawn, what).toBe(seq);
    }
    expect(canvas()).toBe(picture);
    expect(cleared).toBe(wiped);
    expect(backend.started).toEqual([]);
    expect(backend.stops).toBe(0);
  });

  it("画面停了以后，互换、收起小图、开关信纸，仍然说停了", async () => {
    await play();
    await pass(1300);
    for (const [, move] of MOVES) {
      await finish(move());
      expectStopped();
      await pass(250, expectStopped);
    }
    expect(requests()).toBe(2);
  });

  it("画面显示多大就取多清楚，互换后从下一帧起换", async () => {
    vi.stubGlobal("devicePixelRatio", 2);
    /** 画面在屏幕上占多宽，按设备像素算。 */
    const wide = () => {
      const { width, transform } = canvas().closest<HTMLElement>(".pl-app-card")!.style;
      return Math.round(parseFloat(width) * Number(/scale\((.+)\)/.exec(transform)?.[1] ?? 1) * 2);
    };
    await show();
    await backend.live();
    const small = wide();
    expect(backend.asked[0]!.edge).toBe(small);
    await answer(frame(1, 5, 640, 360));
    expect([canvas().width, canvas().height]).toEqual([640, 360]);

    await finish(swap());
    const full = wide();
    expect(full).toBeGreaterThan(small * 3);
    expect(requests()).toBe(2);
    await answer(frame(2, 5, 640, 360));
    expect(backend.asked[2]!.edge).toBe(full);
    await answer(frame(3, 5, 1920, 1080));
    expect([canvas().width, canvas().height]).toEqual([1920, 1080]);

    await finish(swap());
    await answer(frame(4, 5, 1920, 1080));
    expect(backend.asked[4]!.edge).toBe(small);
  });

  it("页面不可见时不再请求，回来后继续；新画面画出来之前，留着的旧画面不算实时", async () => {
    await play();
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
    const change = async () => {
      act(() => void document.dispatchEvent(new Event("visibilitychange")));
      await settle();
    };
    await change();
    await answer(frame(2));
    await pass(2000);
    expect(requests()).toBe(2);
    expect(drawn).toBe(1);
    hidden.mockReturnValue(false);
    await change();
    expectStopped();
    expect(requests()).toBe(3);
    await answer(frame(3));
    await pass(250);
    expectLive();
    expect(backend.stops).toBe(0);
  });

  it("停止采集后不再请求，不留旧画面；再开始时，不沿用上次看到的情况", async () => {
    await play();
    await pass(1300);
    expectStopped();
    await finish(openLetter("picture"));
    await click("停止采集");
    expect(backend.stops).toBe(1);
    await backend.pushCapture({ phase: "stopping" });
    expect(screen.queryByLabelText("主机画面")).toBeNull();
    await answer(frame(2));
    await backend.pushCapture({ phase: "idle" });
    await pass(1000);
    expect(screen.queryByLabelText("主机画面")).toBeNull();
    expect(state()).toBe("未连接");
    expect(requests()).toBe(2);
    expect(drawn).toBe(1);

    await backend.live("directShow");
    expect(state()).toBe("正在载入画面");
    expect(within(cover()).getByText("正在载入画面")).toBeTruthy();
    expect(backend.asked[2]).toMatchObject({ generation: 2, after: 0 });
  });

  it("换来源时先清掉旧画面；旧来源迟到的画面不画，迟到的旧状态也不会盖掉新状态", async () => {
    await play();
    const old = backend.view;
    const before = cleared;
    await backend.live("directShow");
    expect(cleared).toBe(before + 1);
    expect(canvas().hasAttribute("data-stale")).toBe(true);
    expect(backend.asked[2]).toMatchObject({ generation: 2, after: 0 });
    await answer(frame(2), backend.asked[1]);
    await pass(250);
    expect(drawn).toBe(1);
    expect(within(cover()).getByText("正在载入画面")).toBeTruthy();
    await backend.pushCapture({ phase: "failed", error: "source_lost" });
    await act(() => emit("capture", old));
    expect(state()).toBe("已中断");
  });

  it("解码途中换了来源，解出来的旧画面不画，也会释放", async () => {
    await play();
    let decode!: () => void;
    vi.stubGlobal("createImageBitmap", () => new Promise((done) => (decode = () => done(bitmap()))));
    await answer(frame(2));
    await backend.live("directShow");
    await act(async () => decode());
    expect(decoded).toBe(2);
    expect(drawn).toBe(1);
    expect(bitmaps.size).toBe(0);
  });

  it("上下文缺失、绘制抛错和正常绘制任意交错，都释放每张图，画成了才推进序号", async () => {
    await show();
    await backend.live();
    expect(backend.asked[0]!.after).toBe(0);
    let after = 0;
    let painted = 0;
    for (const [index, step] of (["noContext", "ok", "throws", "noContext", "ok", "throws", "ok"] as const).entries()) {
      const seq = index + 10;
      paint = step;
      await answer(frame(seq));
      await pass(500);
      if (step === "ok") {
        after = seq;
        painted++;
      }
      expect(requests()).toBe(index + 2);
      expect(backend.asked[index + 1]!.after).toBe(after);
      expect(drawn).toBe(painted);
      expect(decoded).toBe(index + 1);
      expect(bitmaps.size).toBe(0);
    }
  });
});

describe.each(LEADS)("新旧：游戏画面%s", (_, who) => {
  it("第一帧画出来之前，哪里都不说正在采集或实时", async () => {
    await operate(who);
    await finish(openLetter("picture"));
    await backend.live();
    await pass(1000, () => {
      expect(state()).toBe("正在载入画面");
      expect(within(cover()).getByText("正在载入画面")).toBeTruthy();
      expect(within(letter()!).getByText("正在载入画面")).toBeTruthy();
      expect(document.body.textContent).not.toMatch(/正在采集|实时|帧\/秒/);
    });
    // 问的时候还没有，再问一次才有。
    await answer(EMPTY);
    await pass(150);
    await answer(frame(1));
    await pass(250);
    expectLive();
  });

  it("传输卡住超过 1 秒就压暗画面，三处一致地说明，即使后端仍说正常；有了新画面才恢复", async () => {
    await play(who);
    await finish(openLetter("picture"));
    expect(within(letter()!).getByText("正在采集")).toBeTruthy();
    expect(seen(whole())).toContain("实时");
    expect(dimmed()).toBe(false);
    await pass(700);
    expectLive();
    await pass(600);
    expectStopped();
    expect(within(letter()!).getByText("画面已停")).toBeTruthy();
    expect(seen(whole())).toContain("已停");
    expect(dimmed()).toBe(true);
    // 答复了，但没有新画面。
    await answer(EMPTY);
    expect(requests()).toBe(3);
    await pass(250);
    expectStopped();
    await answer(frame(2));
    await pass(250);
    expectLive();
    // 迟到很久的旧画面不算恢复。
    await pass(1300);
    expectStopped();
    await answer(EMPTY);
    await answer(frame(3, 5000));
    expect(drawn).toBe(3);
    expectStopped();
    await pass(400, expectStopped);
  });

  it("路上耽搁的画面按请求发出的时刻算新旧，慢送到的不算实时", async () => {
    await play(who);
    await pass(3000);
    await answer(frame(2, 30));
    expect(drawn).toBe(2);
    expectStopped();
    await pass(600, expectStopped);
  });

  it("每一帧都慢 3 秒时，任何时候都不显示为实时", async () => {
    await operate(who);
    await backend.live();
    let looks = 0;
    const look = () => {
      looks++;
      expect(canvas().hasAttribute("data-stale")).toBe(true);
      if (drawn > 0) expect(document.body.textContent).not.toMatch(NORMAL);
    };
    for (let seq = 1; seq <= 3; seq++) {
      await pass(3000, look);
      await answer(frame(seq, 30));
      look();
    }
    await pass(600, look);
    expect(drawn).toBe(3);
    expect(looks).toBeGreaterThan(100);
  });

  it("答复很快，但画面本身是很早以前采集的，也不算实时", async () => {
    await play(who);
    for (let seq = 2; seq <= 5; seq++) {
      await answer(frame(seq, 1500));
      expect(drawn).toBe(seq);
      await pass(250);
      expectStopped();
    }
  });

  it("后端说画面已停时立刻照办，不等自己发现；后端说恢复了，也要等新画面画出来", async () => {
    await play(who);
    await backend.pushCapture({ phase: "stalled" });
    expectStopped();
    await pass(1500, expectStopped);
    await backend.pushCapture({ phase: "live" });
    expectStopped();
    await answer(EMPTY);
    await answer(frame(2));
    await pass(250);
    expectLive();
  });

  it("后端一直没有收到画面时说明，没有一处说正常", async () => {
    await operate(who);
    await backend.pushCapture({ phase: "waiting", source: "mediaFoundation", generation: 1 });
    expect(within(cover()).getByText("等待第一帧画面")).toBeTruthy();
    expect(state()).toBe("等待画面");
    await backend.pushCapture({ phase: "stalled" });
    expectStopped("一直没有收到画面");
  });

  it.each<[string, () => void]>([
    ["解不开", () => vi.stubGlobal("createImageBitmap", async () => Promise.reject(new Error("broken")))],
    ["取不到", () => void (backend.replies.capture_frame = () => new Promise((_, fail) => setTimeout(fail, 1, "broken")))],
    ["一直没有答复", () => void (backend.replies.capture_frame = () => new Promise(() => {}))],
  ])("画面%s时说明，不会一直显示正在载入，也不说正在采集", async (_, breakDown) => {
    await operate(who);
    breakDown();
    await backend.live();
    let seq = 0;
    const reply = setInterval(() => backend.asked.at(-1)?.reply(frame(++seq)), 20);
    expect(within(cover()).getByText("正在载入画面")).toBeTruthy();
    await pass(3250);
    expectStopped("画面没能显示出来");
    await pass(3000, () => expectStopped("画面没能显示出来"));
    clearInterval(reply);
  });

  it("取不到 2D 上下文时不说正在采集，不推进序号，也释放每张图；恢复后回到实时", async () => {
    await operate(who);
    paint = "noContext";
    await backend.live();
    await answer(frame(5));
    await pass(500);
    // 没有画成，不能推进序号。
    expect(requests()).toBe(2);
    expect(backend.asked[1]!.after).toBe(0);
    expect(drawn).toBe(0);
    expect(decoded).toBe(1);
    expect(bitmaps.size).toBe(0);
    expectStopped("正在载入画面");

    paint = "ok";
    await answer(frame(6));
    expect(drawn).toBe(1);
    expect(backend.asked[2]!.after).toBe(6);
    expect(bitmaps.size).toBe(0);
    await pass(250);
    expectLive();
  });

  it("绘制一直抛错时不推进序号，也释放每张图，超过 1 秒转为已停；恢复后回到实时", async () => {
    await play(who);
    paint = "throws";
    for (let seq = 2; seq <= 4; seq++) {
      await answer(frame(seq));
      await pass(500);
      expect(requests()).toBe(seq + 1);
      expect(backend.asked.at(-1)!.after).toBe(1);
      expect(decoded).toBe(seq);
      expect(bitmaps.size).toBe(0);
    }
    expect(drawn).toBe(1);
    expectStopped();

    paint = "ok";
    await answer(frame(5));
    expect(drawn).toBe(2);
    expect(backend.asked.at(-1)!.after).toBe(5);
    expect(bitmaps.size).toBe(0);
    await pass(250);
    expectLive();
  });

  it("中断时留着压暗的最后一帧，说明原因，并可重新选；停止后不留", async () => {
    await play(who);
    const picture = canvas();
    const wiped = cleared;
    await backend.pushCapture({ phase: "failed", error: "window_minimized" });
    expect(canvas()).toBe(picture);
    expect(cleared).toBe(wiped);
    expect(canvas().hasAttribute("data-stale")).toBe(true);
    expect(within(cover()).getByText("OBS 窗口已最小化")).toBeTruthy();
    expect(state()).toBe("已中断");
    expect(foot()).toBeNull();
    expect(document.body.textContent).not.toMatch(NORMAL);
    await finish(openLetter("picture"));
    expect(within(letter()!).getByRole("alert").textContent).toMatch(/OBS 窗口已最小化.*还原窗口/);
    expect(screen.getByRole<HTMLButtonElement>("button", { name: /彩条测试画面/ }).disabled).toBe(false);
    await backend.pushCapture({ phase: "idle", error: null });
    expect(screen.queryByLabelText("主机画面")).toBeNull();
  });

  it("测试画面始终标明不是主机画面，哪里都不写成正在采集或实时", async () => {
    await operate(who);
    await finish(openLetter("picture"));
    const honest = () => {
      expect(game().getByText("测试画面，不是主机画面")).toBeTruthy();
      expect(document.body.textContent).not.toMatch(/正在采集|实时/);
    };
    await backend.live("testPattern");
    honest();
    await answer(frame(1));
    await pass(250, honest);
    expect(canvas().hasAttribute("data-stale")).toBe(false);
    expect(state()).toBe("测试画面");
    expect(seen(whole())).toContain("测试");
    expect(within(letter()!).getByText("不是主机画面，用来检查显示")).toBeTruthy();
    // 自己发现停了，和后端说停了，说法一样。
    for (const phase of ["live", "stalled"] as const) {
      await pass(1300, honest);
      await backend.pushCapture({ phase });
      honest();
      expect(state()).toBe("测试画面已停");
      expect(within(letter()!).getByText("测试画面已停")).toBeTruthy();
    }
  });
});

it("画面卡住了，后端还说正常，这时单击画面也不会把键盘交给主机", async () => {
  await play("game");
  await backend.pushPad({ grab: "paused" });
  await finish(userEvent.click(canvas()));
  expect(backend.sent("pad_enter")).toEqual([{ grab: "keys" }]);
  await pass(1300);
  expectStopped();
  await finish(userEvent.click(canvas()));
  expect(backend.sent("pad_enter")).toHaveLength(1);
});

it("画面票签右上角的圈，写的是眼下该做什么；中断后不像从来没连过", async () => {
  const ring = () => ticket("picture").parentElement!.querySelector(".pl-app-ticket-mark")!.textContent;
  await show();
  expect(ring()).toBe("选来源");
  await backend.pushCapture({ phase: "opening", source: "obsWindow", generation: 1 });
  expect(ring()).toBe("稍候");
  await backend.pushCapture({ phase: "stalled" });
  expect(ring()).toBe("已停");
  await backend.pushCapture({ phase: "stopping" });
  expect(ring()).toBe("稍候");
  await backend.pushCapture({ phase: "failed", error: "source_lost" });
  expect(ring()).toBe("重选");
  expect(ticket("picture").textContent).toBe("OBS 窗口已中断");
});

it("有设备没释放时，读屏软件从票签上也听得到", async () => {
  await show();
  await backend.pushCapture({ unreleased: true });
  // 贴在上沿的那条提醒，读屏软件不念。
  expect(screen.getByRole("button", { name: /游戏画面.*有设备未释放/ })).toBe(ticket("picture"));
});

it("打开和等首帧用了很久，刚出画面时不说显示不出来", async () => {
  await show();
  await backend.pushCapture({ phase: "opening", source: "mediaFoundation", generation: 1 });
  await pass(4000);
  await backend.pushCapture({ phase: "live" });
  await pass(1000, () => {
    expect(screen.queryByText("画面没能显示出来")).toBeNull();
    expect(state()).not.toBe("画面已停");
  });
});

it.each(LEADS)("游戏画面%s，一直在来就始终是实时，信纸里写明每秒几帧和最长间隔，停了就不写", async (_, who) => {
  await play(who);
  await finish(openLetter("picture"));
  const rate = () => within(letter()!).queryByText(/帧\/秒/)?.textContent;
  for (let seq = 2; seq <= 30; seq++) {
    await pass(100, expectLive);
    await answer(frame(seq));
  }
  await pass(250);
  expect(rate()).toBe("10 帧/秒，最长间隔 100 毫秒");
  if (who === "island") expect(game().getByText("帧/秒").parentElement!.textContent).toBe("10帧/秒");
  await pass(150);
  await answer(frame(31));
  await pass(250);
  expect(rate()).toMatch(/最长间隔 400 毫秒$/);
  await pass(1000);
  expectStopped();
  expect(rate()).toBeUndefined();
});

it("游戏做主角时，底下那行写着键位；键盘在电脑这边，用不着键位时，写帧率和最长间隔", async () => {
  await play("game");
  await pass(100);
  await answer(frame(2));
  await pass(250);
  expect(foot()).toContain("左摇杆");
  expect(foot()).not.toContain("帧/秒");
  await backend.pushPad({ grab: "paused" });
  expect(foot()).not.toContain("左摇杆");
  expect(foot()).toMatch(/\d+ 帧\/秒，最长间隔 \d+ 毫秒$/);
});

it("画面来得忽快忽慢、忽新忽旧时，只要有一处说正常，画面就是 1.25 秒内采集的", async () => {
  await play("game");
  // 固定的随机数，每次跑的都一样。
  let seed = 7;
  const random = (limit: number) => Math.floor(((seed = (seed * 48271) % 2147483647) / 2147483647) * limit);
  /** 多半很快，三次里有一次慢，最慢两秒半。 */
  const delay = () => random(random(3) === 0 ? 2500 : 100);
  /** 正显示着的这一帧是什么时候采集的。 */
  let taken = backend.asked[0]!.at - 5;
  let claims = 0;
  const look = () => {
    const stopped = canvas().hasAttribute("data-stale") && !NORMAL.test(whole().textContent) && /^画面已停/.test(foot()!);
    if (stopped) return;
    claims++;
    expect(performance.now() - taken).toBeLessThanOrEqual(1250);
  };
  for (let seq = 2; seq <= 80; seq++) {
    await pass(delay(), look);
    // 后端在收到请求之后的某一刻，交出当时最新的一帧。剩下的时间花在路上。
    const { at } = backend.asked.at(-1)!;
    const sent = at + random(performance.now() - at + 1);
    taken = Math.max(taken, sent - delay());
    await answer(frame(seq, sent - taken));
    look();
  }
  expect(drawn).toBe(80);
  expect(claims).toBeGreaterThan(50);
});

describe("设备没有释放", () => {
  it("和故障原因一起说明；没有故障时单独说明", async () => {
    await show();
    await finish(openLetter("picture"));
    await backend.live("mediaFoundation");
    await backend.pushCapture({ phase: "failed", error: "frames_stopped" });
    const paper = within(letter()!);
    expect(screen.queryByText(/没能确认.*已释放/)).toBeNull();
    expect(whole().textContent).not.toContain("释放");
    await backend.pushCapture({ unreleased: true });
    expect(paper.getByText(/超过 5 秒没有新画面/)).toBeTruthy();
    expect(paper.getByText(/没能确认.*已释放/).parentElement!.textContent).toMatch(
      /能正常打开就不用处理.*打不开.*重启 PokoLoom/,
    );
    expect(whole().textContent).toContain("未释放");
    await backend.pushCapture({ phase: "idle", error: null });
    expect(paper.queryByText(/超过 5 秒没有新画面/)).toBeNull();
    expect(paper.getByText(/没能确认.*已释放/)).toBeTruthy();
    expect(whole().textContent).toContain("未释放");
  });

  it.each(LEADS)("游戏画面%s，换到别的来源后，信纸和票签上仍有提醒，票签里没有设备名", async (_, who) => {
    await show(who);
    await backend.live("mediaFoundation");
    await backend.pushCapture({ phase: "failed", error: "frames_stopped", unreleased: true });
    await finish(openLetter("picture"));
    await backend.live("obsWindow");
    await answer(frame(1));
    await pass(250);
    expect(canvas().hasAttribute("data-stale")).toBe(false);
    expect(within(letter()!).getByText(/没能确认.*已释放/)).toBeTruthy();
    expect(whole().textContent).toContain("未释放");
    expect(whole().outerHTML).not.toContain("秘密");
    expect(document.body.textContent).not.toContain("秘密");
  });

  it.each(LEADS)("游戏画面%s，票签上的提醒看得到，不是只给读屏软件的", async (_, who) => {
    await show(who);
    await backend.live();
    await answer(frame(1));
    await pass(250);
    await backend.pushCapture({ unreleased: true });
    expect(seen(whole())).toContain("未释放");
  });
});

it.each<[string, () => Promise<unknown>]>([
  ["取画面出错", () => act(async () => backend.asked.at(-1)!.fail("broken"))],
  ["取画面没有答复", () => pass(5000)],
  ["采集中断", () => backend.pushCapture({ phase: "failed", error: "source_lost" })],
])("%s时，手柄按钮和急停照常可用", async (_, trouble) => {
  await show("game");
  await backend.ready();
  await backend.live();
  await trouble();
  for (const button of [screen.getByRole("button", { name: "手柄" }), stopButton()]) {
    expect(button.closest("[inert]")).toBeNull();
  }
  await click("手柄");
  expect(backend.sent("pad_open")).toHaveLength(1);
  await backend.pushPad({ open: true, grab: "keys" });
  await finish(userEvent.click(stopButton()));
  expect(backend.sent("gamepad_end")).toEqual([{ emergency: true }]);
  expect(screen.getByText("急停：固件已处理松键")).toBeTruthy();
});
