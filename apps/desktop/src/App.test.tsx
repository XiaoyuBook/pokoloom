import { EditorSession, vec } from "@pokoloom/island-editor/core";
import { MockControllerClient } from "@pokoloom/virtual-gamepad/mock";
import { emit } from "@tauri-apps/api/event";
import { act, cleanup, createEvent, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { CaptureController } from "./api";
import type { CaptureView } from "./api";
// 由 Rust 测试生成，见 src-tauri/tests/workspace.rs。
import furniture from "./api/fixtures/furniture.json";
import { FakeBackend, LOST } from "./test/backend";
import {
  EMPTY,
  FURNITURE,
  closeLetter,
  desktop,
  isolate,
  launch,
  lead,
  letter,
  openLetter,
  openSheet,
  snapshot,
  start,
  swap,
  ticket,
} from "./test/desktop";

isolate();
// 编辑器单独成块，第一次载入要一会儿。先载入好，后面的等待才不会超时。
beforeAll(() => import("./stage/Editor"));

/** 有素材目录，还没有蓝图：铺着的是示意小岛，有俯瞰和地块之分。 */
const ISLAND = snapshot({ ...furniture, blueprint: null }, null);
/** 连着采集，还没有收到画面。 */
const LIVE: CaptureView = {
  version: 1,
  generation: 1,
  phase: "live",
  source: "directShow",
  error: null,
  unreleased: false,
};

/** 打开桌面软件，默认岛上有四张长椅。`live` 时连着采集，右上角贴着游戏画面；`linked` 时连着设备。 */
async function boot({ plan = FURNITURE, live = false, linked = false } = {}): Promise<FakeBackend> {
  const backend = new FakeBackend();
  backend.replies.get_snapshot = () => plan;
  if (live) {
    backend.replies.capture_state = () => LIVE;
    backend.replies.capture_frame = () => new Promise(() => {});
  }
  await start();
  await screen.findByRole("application");
  if (linked) await backend.ready();
  return backend;
}

// 样式没有载入，逐个检查按钮有没有藏起来只会变慢。
const button = (name: string | RegExp) => screen.getByRole<HTMLButtonElement>("button", { name, hidden: true });
/** 停过以后，设备票签上也会写「急停后已停用」，所以从头对起。 */
const stop = () => screen.getByRole<HTMLButtonElement>("button", { name: /^急停/ });
/** 岛的画面。焦点在这里时，快捷键归编辑器。 */
const view = () => screen.getByRole("application");
/** 用鼠标点过岛：焦点到了编辑器里。 */
const touchIsland = () => act(() => view().focus());
const selectAll = () => userEvent.keyboard("{Control>}a{/Control}");
/** 盖在小图上的按钮，点它就互换。 */
const flip = () => screen.queryByRole("button", { name: /^让.+做主角$/, hidden: true });
const expanded = () => (["plan", "picture", "device"] as const).filter((id) => ticket(id).ariaExpanded === "true");

const ESCAPE = { key: "Escape", code: "Escape" };

const question = () => screen.queryByRole("dialog", { name: "岛上有没保存的改动" });
/** 岛上有没保存的改动，又要换一份蓝图：先弹出询问。 */
async function ask(): Promise<void> {
  touchIsland();
  await selectAll();
  await userEvent.keyboard("{Delete}");
  await openLetter("plan");
  await userEvent.click(button("换一份蓝图"));
  expect(question()).not.toBeNull();
}

describe("外壳", () => {
  it.each<[string, () => Promise<unknown>, string | null]>([
    ["岛", async () => {}, null],
    ["游戏画面", swap, null],
    ["蓝图", () => openLetter("plan"), "blueprint_rotating_furniture"],
    ["画面来源", () => openLetter("picture"), "游戏画面"],
    ["设备", () => openLetter("device"), "输入设备"],
    ["平面图和材料", () => openSheet("drawing"), "blueprint_rotating_furniture.json"],
    ["素材目录", () => openSheet("catalog"), "catalog.sample.json"],
    ["键位", () => openSheet("keys"), "键位"],
  ])("%s：设备未连接，急停不可用", async (_, go, title) => {
    desktop(FURNITURE);
    await start();
    await go();
    expect(screen.queryAllByRole("dialog")).toHaveLength(title === null ? 0 : 1);
    if (title !== null) expect(screen.getByRole("dialog", { name: title })).toBe(letter());
    expect(stop().disabled).toBe(true);
    expect(stop().textContent).toContain("未连接");
    expect(within(screen.getByLabelText("设备状态")).getAllByText("未连接")).toHaveLength(2);
  });

  it.each<[string, () => unknown]>([
    ["在浏览器里", () => {}],
    ["没有素材目录时", () => desktop(EMPTY)],
  ])("%s也一打开就是岛：先铺开示意小岛，小图的位置空着，点它去连画面", async (_, prepare) => {
    prepare();
    launch();
    expect(await screen.findByText(/^地形是示意的/)).toBeTruthy();
    expect(lead()).toBe("island");
    expect(letter()).toBeNull();
    expect(flip()).toBeNull();
    await userEvent.click(button(/^贴邮票处/));
    expect(screen.getByRole("dialog", { name: "游戏画面" })).toBe(letter());
    expect(expanded()).toEqual(["picture"]);
  });

  it.each(["twinjoy", "simulatedTwinjoy"])("上次用过 %s，又只有一个来源可选，也不会自己连接", async (kind) => {
    localStorage.setItem("pokoloom.gamepad.device", kind);
    const { calls } = desktop(FURNITURE, {
      gamepad_ports: () => ["COM3"],
      capture_sources: () => [{ kind: "obsWindow", items: [{ id: 1, name: "投影" }], failed: false }],
    });
    await start();
    await openLetter("picture");
    expect(await screen.findByText("投影")).toBeTruthy();
    await swap();
    await openLetter("device");
    if (kind === "twinjoy") expect(await screen.findByRole("button", { name: "COM3" })).toBeTruthy();
    await swap();
    // 只问过现状，列过有什么可选。
    const lists = ["gamepad_ports", "capture_sources"];
    const asked = calls.map(([name]) => name).filter((name) => /^(gamepad|pad|capture)_/.test(name));
    expect(asked.filter((name) => !name.endsWith("_state") && !lists.includes(name))).toEqual([]);
  });

  it("上次的岛还没读完时写明正在打开，不先铺一座空的", async () => {
    const backend = new FakeBackend();
    const { promise, resolve } = Promise.withResolvers<unknown>();
    backend.replies.restore_recent = () => promise;
    launch();
    await act(() => vi.dynamicImportSettled());
    expect(screen.getByText("正在打开上次的岛…")).toBeTruthy();
    expect(screen.queryByRole("application")).toBeNull();
    await act(async () => resolve({ catalog: false, blueprint: false, pack: null, problems: [] }));
    expect(await screen.findByRole("application")).toBeTruthy();
  });

  it("自动建造和背包盘点标明开发中，虚拟手柄真的能用", async () => {
    const backend = await boot({ linked: true });
    await openLetter("plan");
    const later = screen.getAllByText("开发中").map((mark) => mark.closest("details")!);
    expect(later.map((one) => one.querySelector("summary")!.textContent)).toEqual([
      "自动建造 开发中",
      "背包盘点 开发中",
    ]);
    // 只说明以后能做什么，没有可以按的东西。
    for (const one of later) expect(one.querySelector("button, input, a")).toBeNull();
    expect(screen.queryByRole("button", { name: /自动建造|施工|背包/ })).toBeNull();
    await userEvent.click(button("手柄"));
    expect(backend.names()).toEqual(["pad_open"]);
  });
});

describe("昼夜", () => {
  const theme = () => document.documentElement.dataset.theme;
  const sky = () => screen.findByTitle(/^昼夜：/);
  /** 电脑此刻用的是浅色还是深色，可以中途换。 */
  function computer(light: boolean) {
    const listeners = new Set<() => void>();
    vi.stubGlobal("matchMedia", (query: string) => ({
      get matches() {
        return light && query === "(prefers-color-scheme: light)";
      },
      addEventListener: (_: string, run: () => void) => listeners.add(run),
      removeEventListener: (_: string, run: () => void) => listeners.delete(run),
    }));
    return (next: boolean) =>
      act(() => {
        light = next;
        for (const run of [...listeners]) run();
      });
  }
  // 根节点不随界面卸载，上一次写的要先清掉。
  beforeEach(() => {
    delete document.documentElement.dataset.theme;
  });

  it("默认跟随系统，系统换了也跟着换", async () => {
    const change = computer(true);
    launch();
    expect((await sky()).textContent).toBe("随系统");
    expect(theme()).toBe("light");
    change(false);
    expect(theme()).toBe("dark");
    change(true);
    expect(theme()).toBe("light");
  });

  it("昼夜按钮的提示写着现在是什么、再按会换成什么", async () => {
    computer(false);
    launch();
    for (const [now, next] of [["随系统", "白天"], ["白天", "夜晚"], ["夜晚", "随系统"]]) {
      const button = await sky();
      expect(button.title).toBe(`昼夜：${now}。单击换成${next}`);
      await userEvent.click(button);
    }
  });

  it("在岛的右侧换：写到根节点并记住，之后不再跟随系统", async () => {
    const change = computer(false);
    launch();
    expect(theme()).toBe("dark");
    // 先换成与系统相反的，一按就看得出变化。
    await userEvent.click(await sky());
    expect((await sky()).textContent).toBe("白天");
    expect(theme()).toBe("light");
    cleanup();
    delete document.documentElement.dataset.theme;

    launch();
    expect((await sky()).textContent).toBe("白天");
    expect(theme()).toBe("light");
    await userEvent.click(await sky());
    expect((await sky()).textContent).toBe("夜晚");
    expect(theme()).toBe("dark");
    change(true);
    expect(theme()).toBe("dark");
    change(false);
    await userEvent.click(await sky());
    expect((await sky()).textContent).toBe("随系统");
    change(true);
    expect(theme()).toBe("light");
  });
});

describe("互换", () => {
  it("按 F 或点小图，岛和游戏画面互换", async () => {
    await boot({ live: true });
    expect(lead()).toBe("island");
    await userEvent.keyboard("f");
    expect(lead()).toBe("game");
    // 大写锁定开着也一样。
    await userEvent.keyboard("F");
    expect(lead()).toBe("island");
    await userEvent.click(button("让游戏画面做主角"));
    expect(lead()).toBe("game");
    await userEvent.click(button("让blueprint_rotating_furniture做主角"));
    expect(lead()).toBe("island");
  });

  it("用键盘按小图，焦点跟到新的小图上，再按一次就换回来；用鼠标点时焦点不留在小图上", async () => {
    await boot({ live: true });
    act(() => flip()!.focus());
    for (const next of ["game", "island", "game"]) {
      await userEvent.keyboard("{Enter}");
      expect(lead()).toBe(next);
      await waitFor(() => expect(document.activeElement).toBe(flip()));
    }
    // 焦点留在小图上的话，快捷键就到不了编辑器。
    await userEvent.click(flip()!);
    await act(() => new Promise((done) => requestAnimationFrame(done)));
    expect(lead()).toBe("island");
    expect(document.activeElement).toBe(document.body);
  });

  it.each<[string, KeyboardEventInit]>([
    ["Ctrl+F", { ctrlKey: true }],
    ["Alt+F", { altKey: true }],
    ["Win+F", { metaKey: true }],
    ["按住 F 不放时重复发出的键", { repeat: true }],
  ])("%s不互换", async (_, init) => {
    desktop(FURNITURE);
    await start();
    fireEvent.keyDown(document.body, { key: "f", ...init });
    expect(lead()).toBe("island");
    fireEvent.keyDown(document.body, { key: "f" });
    expect(lead()).toBe("game");
  });

  it("在输入框里打字、正在选新键位时，F 是普通的字", async () => {
    await boot();
    const find = screen.getByRole<HTMLInputElement>("searchbox", { name: "查找物件" });
    await userEvent.type(find, "furn F");
    expect(find.value).toBe("furn F");
    const sheet = await openSheet("catalog");
    const field = within(sheet).getByRole<HTMLInputElement>("searchbox");
    await userEvent.type(field, "furn F");
    expect(field.value).toBe("furn F");
    expect(lead()).toBe("island");

    await openSheet("keys");
    await userEvent.click(button(/^A：/));
    await userEvent.keyboard("[KeyF]");
    expect(lead()).toBe("island");
    expect(screen.getByText(/^F 正用来按/)).toBeTruthy();
  });

  it("正在询问没保存的改动时不互换，问完就可以", async () => {
    await boot();
    await ask();
    await userEvent.keyboard("f");
    expect(lead()).toBe("island");
    await userEvent.click(button("返回"));
    await userEvent.keyboard("f");
    expect(lead()).toBe("game");
  });

  it("两张画面都不重建：规划、撤销记录和打开的信纸都还在", async () => {
    await boot({ live: true });
    const [island, game] = [view(), screen.getByRole("img", { name: "主机画面" })];
    touchIsland();
    await selectAll();
    await userEvent.keyboard("{Delete}");
    const paper = await openLetter("device");
    for (const next of ["game", "island"]) {
      await swap();
      expect(lead()).toBe(next);
      expect(view()).toBe(island);
      expect(screen.getByRole("img", { name: "主机画面" })).toBe(game);
      expect(letter()).toBe(paper);
      expect(screen.getByText("还没放东西")).toBeTruthy();
    }
    await userEvent.click(button("撤销"));
    expect(screen.getByText("4 件")).toBeTruthy();
  });

  it("键盘归主机时按 F 是在操作主机，小图和信纸就不提它", async () => {
    const backend = await boot({ live: true, linked: true });
    const paper = await openLetter("picture");
    const says = () => [flip()!.title, within(paper).getByText(/互换。$/).textContent];
    const both = ["互换（F）", "点小图，或者按 F，岛和游戏画面就互换。"];
    expect(says()).toEqual(both);
    await backend.pushPad({ open: true, grab: "keys" });
    expect(says()).toEqual(["互换", "点小图，岛和游戏画面就互换。"]);
    await backend.pushPad({ grab: "paused" });
    expect(says()).toEqual(both);
  });

  // 键盘钩子只拦下有键位、设备也有的键，其余的照样送到还拿着焦点的主窗口。
  // 反例：把 F 的键位解绑或改掉以后，操作主机时按 F，正看着的游戏画面被换走。
  it.each(["keys", "all"] as const)("键盘归主机（%s）时，漏到主窗口的 F 不互换；还回来就可以", async (grab) => {
    const backend = await boot({ live: true, linked: true });
    await backend.pushPad({ open: true, grab });
    await userEvent.keyboard("f");
    expect(lead()).toBe("island");
    await backend.pushPad({ grab: "paused" });
    await userEvent.keyboard("f");
    expect(lead()).toBe("game");
  });

  // 反例：看着小图操作主机时按 Delete，岛上选中的物件被删掉；按 X 换了工具。
  it("键盘归主机时，漏到主窗口的键不动岛上的规划；还回来照旧", async () => {
    const backend = await boot({ linked: true });
    const tool = () => view().dataset.tool;
    touchIsland();
    await selectAll();
    await backend.pushPad({ open: true, grab: "keys" });
    const before = tool();
    // 焦点在画面上，和焦点不在任何控件上，走的是两条路。
    for (const rest of [false, true]) {
      if (rest) act(() => view().blur());
      expect(document.activeElement === view()).toBe(!rest);
      for (const press of ["{Delete}", "{Backspace}", "x"]) {
        await userEvent.keyboard(press);
        expect(screen.queryByText("还没放东西"), press).toBeNull();
        expect(tool(), press).toBe(before);
      }
    }
    await backend.pushPad({ grab: "paused" });
    await userEvent.keyboard("{Delete}");
    expect(screen.getByText("还没放东西")).toBeTruthy();
    await backend.pushPad({ grab: "keys" });
    await userEvent.keyboard("{Control>}z{/Control}");
    expect(screen.getByText("还没放东西")).toBeTruthy();
  });

  // 反例：用鼠标点「手柄」打开浮窗后焦点还在那个按钮上，操作主机时按到没有键位的空格或回车，
  // 浏览器当成在按这个按钮，浮窗被关掉。别的按钮、票签也一样。
  it("键盘归主机时，漏到主窗口的空格、回车不按动拿着焦点的按钮；还回来照旧", async () => {
    const backend = await boot({ linked: true });
    const device = ticket("device");
    act(() => device.focus());
    await backend.pushPad({ open: true, grab: "keys" });
    for (const press of ["{Enter}", " "]) {
      await userEvent.keyboard(press);
      expect(expanded(), press).toEqual([]);
      expect(document.activeElement, press).toBe(device);
    }
    // 「手柄」按钮也一样：点它打开浮窗以后焦点就留在它上面。
    const pad = document.querySelector<HTMLButtonElement>(".pl-app-pad")!;
    act(() => pad.focus());
    await userEvent.keyboard(" {Enter}");
    expect(backend.sent("pad_close")).toEqual([]);
    act(() => device.focus());
    // 系统快捷键是留给电脑的，不拦。
    const passed = vi.fn();
    document.addEventListener("keydown", passed);
    await userEvent.keyboard("{Control>}c{/Control}");
    document.removeEventListener("keydown", passed);
    expect(passed.mock.calls.some(([event]) => (event as KeyboardEvent).key === "c")).toBe(true);
    await backend.pushPad({ grab: "paused" });
    await userEvent.keyboard("{Enter}");
    expect(expanded()).toEqual(["device"]);
  });

  it("小图占着右上角多大一块，告诉了编辑器；收起来就只占一条边", async () => {
    await boot({ live: true });
    const stage = document.querySelector<HTMLElement>(".pl-app-stage")!;
    const width = () => parseFloat(stage.style.getPropertyValue("--pl-keep-corner"));
    const full = width();
    expect(full).toBeGreaterThan(200);
    await userEvent.click(button("收起游戏画面的小图"));
    expect(width()).toBeLessThan(60);
    // 看游戏时，岛的镜头不动，占着的地方也不变。
    await swap();
    expect(width()).toBeLessThan(60);
    await swap();
    await userEvent.click(button("拿出游戏画面的小图"));
    expect(width()).toBe(full);
    await swap();
    expect(width()).toBe(full);
  });

  it("收起小图后点不到互换，F 仍能换；岛和游戏各记各的", async () => {
    await boot({ live: true });
    await userEvent.click(button("收起游戏画面的小图"));
    expect(flip()).toBeNull();
    expect(button("拿出游戏画面的小图")).toBeTruthy();
    await swap();
    expect(lead()).toBe("game");
    // 岛的小图没有收起过。
    expect(flip()).not.toBeNull();
    expect(screen.queryByRole("button", { name: /^拿出/ })).toBeNull();
    await swap();
    expect(lead()).toBe("island");
    expect(flip()).toBeNull();
    await userEvent.click(button("拿出游戏画面的小图"));
    await userEvent.click(button("让游戏画面做主角"));
    expect(lead()).toBe("game");
  });

  it("收起小图后停止采集，「贴邮票处」不会还缩在窗口边上；再连上时，画面也不用先拿出来", async () => {
    await boot({ live: true });
    const change = (patch: Partial<CaptureView>) => act(() => emit("capture", { ...LIVE, ...patch }));
    const end = (version: number) => change({ version, phase: "idle", source: null });
    const slot = () => button(/^贴邮票处/).style.cssText;
    await userEvent.click(button("收起游戏画面的小图"));
    await end(2);
    const after = slot();
    await change({ version: 3, generation: 2 });
    expect(button("收起游戏画面的小图")).toBeTruthy();
    expect(flip()).not.toBeNull();
    // 没有收起过时，空位在哪里，就该在哪里。
    await end(4);
    expect(after).toBe(slot());
  });

  describe("动画还没播完时", () => {
    afterEach(() => {
      Reflect.deleteProperty(Element.prototype, "animate");
    });
    /** jsdom 没有动画。这里的一直播着，直到测试让它们播完；取消时和浏览器一样，`finished` 不会兑现。 */
    function slowMotion() {
      const playing = new Set<() => void>();
      const animate = () => {
        const { promise: finished, resolve, reject } = Promise.withResolvers<void>();
        playing.add(resolve);
        const cancel = () => {
          playing.delete(resolve);
          reject(new DOMException("取消了", "AbortError"));
        };
        return { finished, cancel };
      };
      Object.defineProperty(Element.prototype, "animate", { configurable: true, value: animate });
      return () =>
        act(async () => {
          for (const finish of playing) finish();
        });
    }

    it("还没画界面就知道正在采集，小图照样贴上来，贴住时四周弹出短线", async () => {
      const finish = slowMotion();
      const backend = new FakeBackend();
      backend.replies.capture_state = () => LIVE;
      backend.replies.capture_frame = () => new Promise(() => {});
      const capture = new CaptureController();
      await waitFor(() => expect(capture.getState().view.phase).toBe("live"));
      launch(undefined, capture);
      const knock = () => document.querySelector(".pl-app-stage > .pl-app-knock");
      await waitFor(() => expect(knock()).not.toBeNull());
      await finish();
      expect(knock()).toBeNull();
    });

    it.each([
      [5, "game", "让blueprint_rotating_furniture做主角"],
      [6, "island", "让游戏画面做主角"],
    ])("接着按，一共 %i 次 F，也停在该停的那一边", async (times, last, small) => {
      await boot({ live: true });
      const finish = slowMotion();
      await userEvent.keyboard("f".repeat(times));
      expect(document.querySelectorAll("[data-moving]")).toHaveLength(2);
      await finish();
      expect(document.querySelectorAll("[data-moving]")).toHaveLength(0);
      expect(lead()).toBe(last);
      expect(flip()!.getAttribute("aria-label")).toBe(small);
    });
  });
});

it("岛和游戏画面跟着窗口大小变，最小化时不变", async () => {
  let size = { width: 1600, height: 900 };
  const watching = new Set<() => void>();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      readonly run: () => void;
      constructor(run: () => void) {
        this.run = run;
      }
      observe() {
        watching.add(this.run);
      }
      unobserve() {}
      disconnect() {}
    },
  );
  vi.spyOn(Element.prototype, "clientWidth", "get").mockImplementation(() => size.width);
  vi.spyOn(Element.prototype, "clientHeight", "get").mockImplementation(() => size.height);
  const resize = (width: number, height: number) =>
    act(async () => {
      size = { width, height };
      for (const run of watching) run();
    });
  const island = () => {
    const { width, height } = document.querySelector<HTMLElement>('[data-card="island"]')!.style;
    return `${width} ${height}`;
  };
  await boot();
  expect(island()).toBe("1600px 900px");
  await resize(1000, 700);
  expect(island()).toBe("1000px 700px");
  await resize(0, 0);
  expect(island()).toBe("1000px 700px");
});

it("窗口窄时票签缩成一小排，不去挤右下角的手柄和急停", async () => {
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query === "(max-width: 899px), (max-height: 619px)",
    addEventListener() {},
    removeEventListener() {},
  }));
  await boot({ plan: ISLAND });
  expect(ticket("device").querySelector("b")!.textContent).toBe("设备");
});

describe("换完以后", () => {
  afterEach(() => {
    Reflect.deleteProperty(Element.prototype, "animate");
  });
  /** jsdom 没有动画。这里的一直播着，直到测试让它们播完。 */
  function slowMotion() {
    const playing = new Set<() => void>();
    const animate = () => {
      const { promise: finished, resolve, reject } = Promise.withResolvers<void>();
      playing.add(resolve);
      const cancel = () => {
        playing.delete(resolve);
        reject(new DOMException("取消了", "AbortError"));
      };
      return { finished, cancel };
    };
    Object.defineProperty(Element.prototype, "animate", { configurable: true, value: animate });
    return () => act(async () => playing.forEach((finish) => finish()));
  }
  const moving = () => document.querySelectorAll("[data-moving]").length;

  it("系统设了减少动画时直接换好，不播动画", async () => {
    vi.stubGlobal("matchMedia", (query: string) => ({
      matches: query === "(prefers-reduced-motion: reduce)",
      addEventListener() {},
      removeEventListener() {},
    }));
    await boot({ live: true });
    slowMotion();
    await swap();
    expect(lead()).toBe("game");
    expect(moving()).toBe(0);
  });

  it("还没有游戏画面时，换过去再换回来，岛也算换完了", async () => {
    await boot();
    const finish = slowMotion();
    for (const last of ["game", "island"]) {
      await swap();
      expect(lead()).toBe(last);
      expect(moving()).toBe(1);
      await finish();
      expect(moving()).toBe(0);
    }
  });
});

describe("信纸", () => {
  it("同一时间只开一张：点别的票签换一张，再点同一枚就收起", async () => {
    desktop(FURNITURE);
    await start();
    await userEvent.click(ticket("plan"));
    expect(expanded()).toEqual(["plan"]);
    await userEvent.click(ticket("device"));
    expect(expanded()).toEqual(["device"]);
    expect(screen.getAllByRole("dialog")).toEqual([letter()]);
    expect(screen.getByRole("dialog", { name: "输入设备" })).toBeTruthy();
    expect(letter()!.contains(document.activeElement)).toBe(true);
    await userEvent.click(ticket("device"));
    expect(expanded()).toEqual([]);
    expect(letter()).toBeNull();
  });

  it.each<[string, () => Promise<HTMLElement>, "plan" | "picture" | "device"]>([
    ["蓝图", () => openLetter("plan"), "plan"],
    ["画面来源", () => openLetter("picture"), "picture"],
    ["设备", () => openLetter("device"), "device"],
    ["平面图和材料", () => openSheet("drawing"), "plan"],
    ["素材目录", () => openSheet("catalog"), "plan"],
    ["键位", () => openSheet("keys"), "device"],
  ])("%s：打开时焦点跟进去，「收起」和 Esc 都能关，关掉后回到票签", async (_, go, from) => {
    desktop(FURNITURE);
    await start();
    for (const close of [closeLetter, () => userEvent.keyboard("{Escape}")]) {
      const paper = await go();
      expect(paper.contains(document.activeElement)).toBe(true);
      await close();
      expect(letter()).toBeNull();
      expect(document.activeElement).toBe(ticket(from));
    }
  });

  it("从别处打开的，关掉后回到那里；那里已经没有了，就回到票签", async () => {
    await boot();
    const [slot, pad] = [button(/^贴邮票处/), button("手柄")];
    for (const opener of [slot, pad]) {
      await userEvent.click(opener);
      expect(letter()!.contains(document.activeElement)).toBe(true);
      await userEvent.keyboard("{Escape}");
      expect(letter()).toBeNull();
      expect(document.activeElement).toBe(opener);
    }
    await userEvent.click(slot);
    await act(() => emit("capture", LIVE));
    expect(slot.isConnected).toBe(false);
    await closeLetter();
    expect(document.activeElement).toBe(ticket("picture"));
  });

  it.each([
    ["drawing", "plan"],
    ["catalog", "plan"],
    ["keys", "device"],
  ] as const)("大信纸开着时，抽高的是它来的那枚票签：%s", async (sheet, from) => {
    desktop(FURNITURE);
    await start();
    await openSheet(sheet);
    expect([...document.querySelectorAll("[data-open] > [data-ticket]")]).toEqual([ticket(from)]);
  });

  it("大信纸开着时，看得出是从哪枚票签来的；票签不算展开，点它翻回自己那张", async () => {
    desktop(FURNITURE);
    await start();
    await openSheet("drawing");
    const raised = () => [...document.querySelectorAll("[data-open] > [data-ticket]")];
    expect(raised()).toEqual([ticket("plan")]);
    expect(expanded()).toEqual([]);
    await userEvent.click(ticket("plan"));
    expect(raised()).toEqual([ticket("plan")]);
    expect(expanded()).toEqual(["plan"]);
    expect(screen.getAllByRole("dialog")).toEqual([letter()]);
    expect(screen.getByRole("dialog", { name: "blueprint_rotating_furniture" })).toBeTruthy();
  });
});

describe("Esc", () => {
  /** 按一下，或按住不放：系统会接连发出同一个键。 */
  async function escape(repeats = 0): Promise<void> {
    const down = (repeat: boolean) =>
      act(async () => void fireEvent.keyDown(document.activeElement!, { ...ESCAPE, repeat }));
    await down(false);
    for (let i = 0; i < repeats; i++) await down(true);
    fireEvent.keyUp(document.activeElement!, ESCAPE);
  }

  it.each([
    ["按一下", 0],
    ["按住不放", 5],
  ])("%s只处理一件：先是询问，再是信纸，再是浮窗，最后才轮到编辑器", async (_, repeats) => {
    const made = vi.spyOn(EditorSession, "island");
    const backend = await boot({ plan: ISLAND, linked: true });
    await backend.pushPad({ open: true, grab: "paused", notice: "typing" });
    // 在一个地块里放了一块，又正拉着一片区域。没有 WebGL 点不到地面，只能直接操作会话。
    const session = made.mock.results.at(-1)!.value as EditorSession;
    act(() => session.enterPlot(90, 80));
    await userEvent.click(button(/blk_brick/));
    act(() => {
      session.hover(vec(90, 6, 80));
      session.apply();
      session.startArea(vec(88, 6, 80));
    });
    await openLetter("plan");
    await userEvent.click(button("打开蓝图"));

    const left = () =>
      Object.entries({
        询问: question() !== null,
        信纸: letter() !== null,
        浮窗: backend.pad.open,
        区域: session.state.corner !== null,
        地块: session.state.plot !== null,
      }).flatMap(([name, there]) => (there ? [name] : []));
    backend.replies.pad_close = () => void backend.setPad({ open: false });
    expect(left()).toEqual(["询问", "信纸", "浮窗", "区域", "地块"]);
    await escape(repeats);
    expect(left()).toEqual(["信纸", "浮窗", "区域", "地块"]);
    // 又点了一下岛。焦点在信纸外面，也先收信纸。
    touchIsland();
    await escape(repeats);
    expect(left()).toEqual(["浮窗", "区域", "地块"]);
    await escape(repeats);
    expect(left()).toEqual(["区域", "地块"]);
    await backend.pushPad({});
    await escape(repeats);
    expect(left()).toEqual(["地块"]);
    await escape(repeats);
    expect(left()).toEqual([]);
    expect(backend.sent("pad_close")).toHaveLength(1);
  });

  it.each<[string, () => Promise<() => Element | null>]>([
    [
      "正在等新键位",
      async () => {
        await openSheet("keys");
        await userEvent.click(button(/^A：/));
        return () => screen.queryByText(/^请按下给「A」用的键/);
      },
    ],
    [
      "正在问要不要换键位",
      async () => {
        await openSheet("keys");
        await userEvent.click(button(/^A：/));
        await userEvent.keyboard("[KeyF]");
        return () => screen.queryByText(/^F 正用来按/);
      },
    ],
    [
      "正在确认要不要唤醒主机",
      async () => {
        await openLetter("device");
        await userEvent.click(screen.getByText("设备操作"));
        await userEvent.click(button("唤醒主机"));
        return () => screen.queryByRole("group", { name: "确认唤醒主机" });
      },
    ],
  ])("%s时，只取消这一件，信纸还在", async (_, go) => {
    await boot({ linked: true });
    const pending = await go();
    const paper = letter();
    expect(pending()).not.toBeNull();
    await escape();
    expect(pending()).toBeNull();
    expect(letter()).toBe(paper);
    await escape();
    expect(letter()).toBeNull();
  });
});

describe("急停", () => {
  /** 说明结果的地方。没有 WebGL 时，编辑器会另外说明看不到三维画面，那条不算。 */
  const results = () => screen.getAllByRole("alert").filter((one) => !one.closest(".pl-island"));
  const never = () => new Promise(() => {});

  it.each<[string, (backend: FakeBackend) => unknown]>([
    ["什么也没打开", () => {}],
    ["开着蓝图信纸", () => openLetter("plan")],
    ["开着画面信纸", () => openLetter("picture")],
    ["开着设备信纸", () => openLetter("device")],
    ["铺着平面图", () => openSheet("drawing")],
    ["铺着素材目录", () => openSheet("catalog")],
    ["铺着键位图", () => openSheet("keys")],
    ["正在询问没保存的改动", ask],
    [
      "正在打开文件",
      async (backend) => {
        backend.replies.open_blueprint = never;
        await openLetter("plan");
        await userEvent.click(button("换一份蓝图"));
        expect(button("正在打开…").disabled).toBe(true);
      },
    ],
    ["游戏画面做主角", swap],
    ["收起了小图", () => userEvent.click(button("收起游戏画面的小图"))],
    ["浮窗开着，键盘归主机", (backend) => backend.pushPad({ open: true, grab: "keys" })],
    ["浮窗开着，键盘归电脑", (backend) => backend.pushPad({ open: true, grab: "paused" })],
  ])("%s：恰好一个，按一下 Tab 就到，按下就停", async (_, go) => {
    const backend = await boot({ live: true, linked: true });
    await go(backend);
    expect(screen.getAllByRole("button", { name: /急停/ })).toEqual([stop()]);
    expect(stop().closest("[inert]")).toBeNull();
    act(() => (document.activeElement as HTMLElement).blur());
    await userEvent.tab();
    expect(document.activeElement).toBe(stop());
    await userEvent.pointer({ keys: "[MouseLeft>]", target: stop() });
    expect(backend.sent("gamepad_end")).toEqual([{ emergency: true }]);
    expect(await screen.findByText("急停：固件已处理松键")).toBeTruthy();
    const [result, ...rest] = results();
    expect(rest).toEqual([]);
    expect(result!.textContent).toContain("固件已处理松键");
    expect(result!.closest("[inert]")).toBeNull();
  });

  // 漏过来的键一律不起作用，急停是唯一的例外。
  it.each(["{Enter}", " "])("键盘归主机时，焦点在急停上按 %s 照样停", async (press) => {
    const backend = await boot({ live: true, linked: true });
    await backend.pushPad({ open: true, grab: "keys" });
    act(() => (document.activeElement as HTMLElement).blur());
    await userEvent.tab();
    expect(document.activeElement).toBe(stop());
    await userEvent.keyboard(press);
    expect(backend.sent("gamepad_end")).toEqual([{ emergency: true }]);
  });

  it("上次的内容还没读完，急停已经能用", async () => {
    const backend = new FakeBackend();
    backend.replies.get_snapshot = never;
    launch();
    await backend.ready();
    expect(screen.getByText("正在打开上次的岛…")).toBeTruthy();
    await userEvent.pointer({ keys: "[MouseLeft>]", target: stop() });
    expect(backend.sent("gamepad_end")).toEqual([{ emergency: true }]);
  });

  it("正在询问时，除了回答和急停，别的都不能按", async () => {
    await boot({ linked: true });
    await ask();
    const usable = screen.getAllByRole("button").filter((one) => !one.closest("[inert]"));
    expect(usable).toEqual([stop(), ...within(question()!).getAllByRole("button")]);
  });

  it("按下就停，不等松开，一次按下只停一次；停了以后还能再按", async () => {
    const backend = await boot({ linked: true });
    const user = userEvent.setup();
    await user.pointer({ keys: "[MouseLeft>]", target: stop() });
    expect(backend.sent("gamepad_end")).toHaveLength(1);
    // 等这一次有了结果再松开，多停的一次才看得出来。
    await waitFor(() => expect(stop().textContent).toContain("可再按"));
    await user.pointer({ keys: "[/MouseLeft]", target: stop() });
    expect(backend.sent("gamepad_end")).toHaveLength(1);
    await user.click(stop());
    expect(backend.sent("gamepad_end")).toHaveLength(2);
  });

  describe("别的键正按着时，再按左键不会有新的「按下」，只在「移动」里报告", () => {
    /** 真浏览器在这时发出的事件。`button` 是刚变的键，-1 表示没有变。 */
    const chord = (target: Element, buttons: number, button: number, [clientX, clientY]: readonly number[] = [0, 0]) =>
      fireEvent.pointerMove(target, { pointerType: "mouse", buttons, button, clientX, clientY });

    it("右键按着，再按左键也停，松开时不再停一次", async () => {
      const backend = await boot({ linked: true });
      fireEvent.pointerDown(stop(), { pointerType: "mouse", button: 2, buttons: 2 });
      expect(backend.names()).toEqual([]);
      chord(stop(), 3, 0);
      expect(backend.sent("gamepad_end")).toEqual([{ emergency: true }]);
      await waitFor(() => expect(stop().textContent).toContain("可再按"));
      chord(stop(), 3, -1);
      chord(stop(), 2, 0);
      expect(backend.sent("gamepad_end")).toHaveLength(1);
    });

    it("按着右键转镜头时，指针归岛接管，移过来按左键也停；按在别处不停", async () => {
      const backend = await boot({ linked: true });
      // 按钮里面的图案也算。
      const face = stop().querySelector("svg");
      vi.spyOn(document, "elementFromPoint").mockImplementation((x, y) => (x === 1226 && y === 746 ? face : view()));
      chord(view(), 3, 0, [600, 746]);
      expect(backend.names()).toEqual([]);
      chord(view(), 3, 0, [1226, 746]);
      expect(backend.sent("gamepad_end")).toEqual([{ emergency: true }]);
    });

    it("按着左键从上面拖过去不算", async () => {
      const backend = await boot({ linked: true });
      fireEvent.pointerDown(view(), { pointerType: "mouse", button: 0, buttons: 1 });
      chord(stop(), 1, -1);
      expect(backend.names()).toEqual([]);
    });
  });

  it("没有设备时按不动，连上以后才行", async () => {
    const backend = await boot();
    const press = () => fireEvent.pointerDown(stop(), { button: 0, buttons: 1 });
    press();
    expect(backend.names()).toEqual([]);
    await backend.ready();
    press();
    expect(backend.sent("gamepad_end")).toHaveLength(1);
  });

  it("鼠标停在急停上时，提示说的是眼下的情况", async () => {
    const backend = await boot();
    expect(stop().title).toBe("连接输入设备后才能使用");
    await backend.ready();
    expect(stop().title).toMatch(/^松开全部按键.*按住 Esc 一秒/);
  });

  it("右键和中键不停", async () => {
    const backend = await boot({ linked: true });
    await userEvent.pointer([
      { keys: "[MouseRight]", target: stop() },
      { keys: "[MouseMiddle]", target: stop() },
    ]);
    expect(backend.names()).toEqual([]);
  });

  it.each([
    ["回车", "{Enter}"],
    ["空格", " "],
  ])("用键盘按%s也能停", async (_, key) => {
    const backend = await boot({ linked: true });
    await userEvent.tab();
    await userEvent.keyboard(key);
    expect(backend.sent("gamepad_end")).toEqual([{ emergency: true }]);
  });

  it.each<[string, () => unknown, RegExp, string]>([
    ["固件回报已松键", () => "firmwareProcessed", /固件已处理松键.*请看游戏画面确认/, "已停"],
    ["只写出了指令", () => "hostWritten", /固件没有回应.*不能确定按键已松开/, "没确认"],
    ["没能确认", () => "unconfirmed", /无法确认是否松键.*请立即断开设备电源/, "没确认"],
    ["后端报错", () => Promise.reject("internal"), /无法确认是否松键.*请立即断开设备电源/, "没确认"],
    ["设备还没打开过", () => null, /连接已取消.*没有发送过任何按键/, "已停"],
  ])("%s，如实说明；等待回应时不说已经松开", async (_, answer, words, brief) => {
    const backend = await boot({ linked: true });
    const { promise, resolve } = Promise.withResolvers<void>();
    backend.replies.gamepad_ended = () => promise.then(answer);
    // 小票签上放不下邮戳时写的两个字，看游戏时就有。
    await swap();
    const word = () => ticket("device").querySelector(".pl-app-ticket-word")!.textContent;
    await userEvent.click(stop());
    expect(stop().textContent).toBe("急停正在发送");
    expect(word()).toBe("稍候");
    expect(results()).toHaveLength(1);
    expect(results()[0]!.textContent).toMatch(/^急停：正在等待设备回应.*还不能确定按键已松开/);
    await act(async () => resolve());
    expect(results()).toHaveLength(1);
    expect(results()[0]!.textContent).toMatch(words);
    // 按钮和票签上的字，也不能比字条说得更肯定。
    expect(stop().textContent).toBe(`急停${brief}可再按`);
    expect(word()).toBe("停用");
  });

  it("说明收成一行后，再急停一次会重新展开", async () => {
    const backend = await boot({ linked: true });
    backend.replies.gamepad_ended = () => "unconfirmed";
    for (let i = 0; i < 2; i++) {
      await userEvent.click(stop());
      await screen.findByText(/请立即断开设备电源/);
      await userEvent.click(button("收起说明"));
      expect(screen.queryByText(/请立即断开设备电源/)).toBeNull();
      // 收起的只是办法，结果一直都在。
      expect(screen.getByText("急停：无法确认是否松键")).toBeTruthy();
    }
  });
});

describe("在主窗口里按住 Esc", () => {
  /** 假时钟走到的时刻。事件的时刻也跟着它，和真的一样。 */
  let now = 0;
  /** 启动时的等待都过去以后，再换成假时钟。 */
  const freeze = () => {
    now = 0;
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  };
  afterEach(() => {
    vi.useRealTimers();
  });
  const pass = (ms: number) => {
    now += ms;
    act(() => void vi.advanceTimersByTime(ms));
  };
  const send = (type: "keyDown" | "keyUp" | "blur", init: KeyboardEventInit = {}) => {
    const target = type === "blur" ? window : document.activeElement!;
    const event = createEvent[type](target, { ...ESCAPE, ...init });
    Object.defineProperty(event, "timeStamp", { value: now });
    fireEvent(target, event);
  };
  const holding = () => stop().dataset.holding !== undefined;

  it("满一秒就急停，按得再久也只停一次；按住时按钮上看得出来", async () => {
    const backend = await boot({ linked: true });
    freeze();
    expect(holding()).toBe(false);
    send("keyDown");
    expect(holding()).toBe(true);
    // 系统接连发出的同一个键不能让它重新计时。
    for (let i = 0; i < 9; i++) {
      pass(100);
      send("keyDown", { repeat: true });
    }
    pass(99);
    expect(backend.names()).toEqual([]);
    pass(1);
    expect(backend.sent("gamepad_end")).toEqual([{ emergency: true }]);
    expect(holding()).toBe(false);
    await act(async () => {});
    for (let i = 0; i < 30; i++) {
      pass(100);
      send("keyDown", { repeat: true });
    }
    send("keyUp");
    expect(backend.sent("gamepad_end")).toHaveLength(1);
  });

  const LEAVE: [string, "keyUp" | "blur"][] = [
    ["松开", "keyUp"],
    ["切到别的窗口", "blur"],
  ];
  it.each(LEAVE)("不到一秒就%s，不急停，前后几次也不相加", async (_, leave) => {
    const backend = await boot({ linked: true });
    freeze();
    for (let i = 0; i < 3; i++) {
      send("keyDown");
      pass(999);
      send(leave);
      expect(holding()).toBe(false);
    }
    pass(5000);
    expect(backend.names()).toEqual([]);
    send("keyDown");
    pass(1000);
    expect(backend.sent("gamepad_end")).toHaveLength(1);
  });

  it.each<[string, () => void]>([
    ["下拉列表开着，第一下只收起了它", () => {}],
    [
      "一直按着切回这个窗口",
      () => {
        send("keyDown");
        pass(600);
        send("blur");
        pass(600);
      },
    ],
  ])("%s：从看见的那一下算起，满一秒照样停，也只停一次", async (_, before) => {
    const backend = await boot({ linked: true });
    freeze();
    before();
    expect(holding()).toBe(false);
    for (let i = 0; i < 10; i++) {
      send("keyDown", { repeat: true });
      expect(holding()).toBe(true);
      expect(backend.names()).toEqual([]);
      pass(100);
    }
    expect(backend.sent("gamepad_end")).toEqual([{ emergency: true }]);
    await act(async () => {});
    // 停过以后切走再切回来，手还没松开，也不再停。
    send("blur");
    for (let i = 0; i < 30; i++) {
      send("keyDown", { repeat: true });
      pass(100);
    }
    expect(backend.sent("gamepad_end")).toHaveLength(1);
  });

  it.each<[string, (backend: FakeBackend) => unknown]>([
    ["切到别的窗口以后", () => send("blur")],
    [
      "断线的时候",
      async (backend) => {
        await backend.push(LOST);
        send("keyUp");
        await backend.ready();
      },
    ],
  ])("停过一次，%s才松开：下一次按住，第一下没传到页面也照样停", async (_, release) => {
    const backend = await boot({ linked: true });
    freeze();
    send("keyDown");
    pass(1000);
    expect(backend.sent("gamepad_end")).toHaveLength(1);
    await act(async () => {});
    await release(backend);
    pass(60_000);
    for (let i = 0; i < 10; i++) {
      send("keyDown", { repeat: true });
      expect(holding()).toBe(true);
      pass(100);
    }
    expect(backend.sent("gamepad_end")).toHaveLength(2);
  });

  it("正用输入法打字时按住也停：第一下的名字是 Process，后面才是 Escape", async () => {
    const backend = await boot({ linked: true });
    freeze();
    send("keyDown", { key: "Process" });
    expect(holding()).toBe(true);
    pass(500);
    send("keyDown", { repeat: true });
    pass(500);
    expect(backend.sent("gamepad_end")).toEqual([{ emergency: true }]);
    // 打拼音的别的键也叫 Process，不能算。
    await act(async () => {});
    send("keyUp");
    send("keyDown", { key: "Process", code: "KeyN" });
    expect(holding()).toBe(false);
  });

  it.each<[string, KeyboardEventInit]>([
    ["Ctrl+Esc", { ctrlKey: true }],
    ["Alt+Esc", { altKey: true }],
    ["Win+Esc", { metaKey: true }],
    ["别的键", { key: "Enter" }],
  ])("按住的是%s，不急停", async (_, init) => {
    const backend = await boot({ linked: true });
    freeze();
    send("keyDown", init);
    expect(holding()).toBe(false);
    pass(5000);
    expect(backend.names()).toEqual([]);
  });

  it("没有设备时按住也没有用，中途断线就不再急停", async () => {
    const backend = await boot();
    freeze();
    send("keyDown");
    expect(holding()).toBe(false);
    pass(5000);
    send("keyUp");
    await backend.ready();
    send("keyDown");
    pass(500);
    expect(holding()).toBe(true);
    await backend.push(LOST);
    expect(holding()).toBe(false);
    pass(5000);
    expect(backend.names()).toEqual([]);
  });

  it.each<[string, (backend: FakeBackend) => unknown]>([
    ["开着信纸", () => openLetter("device")],
    [
      "焦点在信纸的输入框里",
      async () => userEvent.click(within(await openSheet("catalog")).getByRole("searchbox")),
    ],
    [
      "正在等新键位",
      async () => {
        await openSheet("keys");
        await userEvent.click(button(/^A：/));
      },
    ],
    ["正在询问没保存的改动", ask],
    ["浮窗开着，键盘归电脑", (backend) => backend.pushPad({ open: true, grab: "paused" })],
  ])("%s，也有效", async (_, go) => {
    const backend = await boot({ linked: true });
    await go(backend);
    freeze();
    send("keyDown");
    expect(holding()).toBe(true);
    await act(async () => {});
    pass(1000);
    expect(backend.sent("gamepad_end")).toEqual([{ emergency: true }]);
  });

  it.each(LEAVE)("界面卡住，定时器还没轮到就已经%s时，按实际按了多久算", async (_, leave) => {
    const backend = await boot({ linked: true });
    freeze();
    send("keyDown");
    now += 999;
    send(leave);
    expect(backend.names()).toEqual([]);
    send("keyDown");
    now += 1000;
    send(leave);
    expect(backend.sent("gamepad_end")).toHaveLength(1);
    await act(async () => {});
    pass(5000);
    expect(backend.sent("gamepad_end")).toHaveLength(1);
  });

  it("按住 Esc 的时候松开别的键，照样计时，满一秒就急停", async () => {
    const backend = await boot({ linked: true });
    freeze();
    send("keyDown");
    pass(500);
    // 刚才还按着方向键，现在松开了，Esc 没有松。
    send("keyUp", { key: "w", code: "KeyW" });
    expect(holding()).toBe(true);
    pass(500);
    expect(backend.sent("gamepad_end")).toEqual([{ emergency: true }]);
  });

  it("浮窗那边按住时，这里的按钮也看得出来", async () => {
    const backend = await boot({ linked: true });
    await backend.pushPad({ open: true, grab: "keys", stopping: true });
    expect(holding()).toBe(true);
    await backend.pushPad({ stopping: false });
    expect(holding()).toBe(false);
  });
});

describe("输入设备", () => {
  it("浏览器里不能连接，也不冒充模拟设备", async () => {
    launch();
    await openLetter("device");
    expect(screen.getByText(/连接设备需要桌面软件/)).toBeTruthy();
    expect(screen.queryByLabelText("设备类型")).toBeNull();
    expect(button("连接").disabled).toBe(true);
    expect(screen.queryByText(/模拟设备/)).toBeNull();
  });

  it("互换、开关信纸都不断开会话，随时能急停并看到如实的结果", async () => {
    desktop(FURNITURE);
    const client = new MockControllerClient();
    client.faults.stop = "unconfirmed";
    await start(client);
    await openLetter("device");
    await userEvent.click(button("连接"));
    await waitFor(() => expect(stop().disabled).toBe(false));
    await swap();
    await openSheet("catalog");
    expect(client.getState().connection).toBe("connected");
    expect(within(screen.getByLabelText("设备状态")).getByText(/已连接.*模拟设备/)).toBeTruthy();
    await userEvent.click(stop());
    expect(await screen.findByText("「模拟设备」急停：无法确认是否松键")).toBeTruthy();
    expect(client.getState().connection).toBe("stopped");
    await openLetter("device");
    expect(screen.getAllByText(/无法确认是否松键/)).toHaveLength(1);
    expect(screen.getAllByRole("button", { name: /^急停/ })).toHaveLength(1);
  });
});
