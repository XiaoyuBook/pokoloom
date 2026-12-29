import { DEFAULT_SETTINGS, GamepadSession, KEY_CODES, PAD_SIZES, toConfig } from "@pokoloom/virtual-gamepad";
import { emit } from "@tauri-apps/api/event";
import { clearMocks } from "@tauri-apps/api/mocks";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { StrictMode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { FloatingPad } from "../components/FloatingPad";
import padViews from "./fixtures/pad.json";
import { EASYCON_LOST, EASYCON_READY, FakeBackend, KEYS, LOST, READY } from "../test/backend";
import { CaptureController } from "./capture";
import { DeviceController } from "./controller";
import { PadController, PadOverlay } from "./pad";
import type { CaptureView, GamepadView, PadView } from "./types";

let backend: FakeBackend;
let session: GamepadSession;

beforeEach(() => {
  vi.stubGlobal("scrollTo", () => {});
  vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  localStorage.clear();
});
afterEach(() => {
  cleanup();
  session?.dispose();
  clearMocks();
  vi.unstubAllGlobals();
});

const button = (name: string | RegExp) => screen.getByRole<HTMLButtonElement>("button", { name });
const click = (name: string | RegExp) => userEvent.click(button(name));

/** 与 `src-tauri/tests/pad.rs` 共用：Rust 用它核对默认键位按出来的确实是那些键。改动后用 `UPDATE_FIXTURES=1` 重新生成。 */
it("生成后端测试使用的默认键位", () => {
  const actual = { config: toConfig(DEFAULT_SETTINGS), keys: [...KEY_CODES] };
  const path = "src/api/fixtures/pad-config.json";
  if (process.env.UPDATE_FIXTURES || !existsSync(path)) {
    writeFileSync(path, `${JSON.stringify(actual, null, 2)}\n`);
  }
  expect(JSON.parse(readFileSync(path, "utf8"))).toEqual(JSON.parse(JSON.stringify(actual)));
});

describe("主窗口", () => {
  let pad: PadController;
  const show = async (view: GamepadView = READY, page = "gamepad", replies: FakeBackend["replies"] = {}) => {
    backend = new FakeBackend();
    backend.setGamepad(view);
    Object.assign(backend.replies, replies);
    location.hash = `#/${page}`;
    const devices = new DeviceController();
    session = new GamepadSession(devices);
    pad = new PadController();
    await devices.started;
    render(<App gamepad={session} devices={devices} pad={pad} capture={new CaptureController()} />);
  };

  it("浏览器里不能打开，但可以看和改键位", async () => {
    location.hash = "#/gamepad";
    session = new GamepadSession(new DeviceController());
    render(<App gamepad={session} pad={new PadController()} capture={new CaptureController()} />);
    expect(button("打开虚拟手柄").disabled).toBe(true);
    expect(screen.getByText(/浏览器里不能打开/)).toBeTruthy();
    await click(/^A：/);
    await userEvent.keyboard("u");
    expect(button(/^A：/).textContent).toContain("U");
    expect(localStorage.getItem("pokoloom.pad")).toContain("KeyU");
  });

  it("连上设备后才能打开；带上键位、大小和上次的位置，不会连开两次", async () => {
    localStorage.setItem("pokoloom.pad.place", "[-1200,340]");
    await show(LOST);
    expect(button("打开虚拟手柄").disabled).toBe(true);
    expect(screen.getByText("先连接设备。")).toBeTruthy();
    await backend.ready();
    let opened!: (value: unknown) => void;
    backend.replies.pad_open = () => new Promise((resolve) => (opened = resolve));
    await click("打开虚拟手柄");
    expect(button("打开虚拟手柄").disabled).toBe(true);
    void pad.open();
    expect(backend.sent("pad_open")).toEqual([
      { config: toConfig(DEFAULT_SETTINGS), size: PAD_SIZES.m, place: [-1200, 340] },
    ]);
    await act(async () => opened(undefined));
    await backend.pushPad({ open: true, grab: "keys" });
    expect(screen.getByText("悬浮窗已打开：键盘归主机。")).toBeTruthy();
    expect(within(screen.getByLabelText("在悬浮窗上")).getByText("暂停或继续")).toBeTruthy();
    await click("关闭虚拟手柄");
    expect(backend.names()).toEqual(["pad_open", "pad_close"]);
  });

  it.each(["", "null", "[1]", '["a",2]', "[1.5,2]", "{}", "坏的"])("上次的位置是 %j 时，由后端决定放哪里", async (saved) => {
    localStorage.setItem("pokoloom.pad.place", saved);
    await show();
    await click("打开虚拟手柄");
    expect(backend.sent("pad_open")).toMatchObject([{ place: null }]);
  });

  it("打不开时说明原因和办法，可以再试", async () => {
    await show();
    backend.replies.pad_open = () => {
      throw "pad_input_failed";
    };
    await click("打开虚拟手柄");
    expect(await screen.findByText(/不能接管键盘和鼠标.*安全软件/)).toBeTruthy();
    expect(document.body.textContent).not.toContain("pad_input_failed");
    delete backend.replies.pad_open;
    await click("打开虚拟手柄");
    expect(screen.queryByText(/不能接管键盘和鼠标/)).toBeNull();
  });

  it("改键位和大小立即用到悬浮窗上，下次启动还在", async () => {
    await show();
    await backend.pushPad({ open: true, grab: "paused" });
    await click(/^B：/);
    await userEvent.keyboard("{F1}");
    expect(screen.getByText(/这个键要留给电脑/)).toBeTruthy();
    await userEvent.keyboard("0");
    await userEvent.click(screen.getByRole("radio", { name: "大" }));
    const sent = backend.sent("pad_configure") as { config: { keyboard: [string, string][] } }[];
    expect(sent.at(-1)!.config.keyboard).toContainEqual(["Digit0", "b"]);
    expect(backend.sent("pad_place")).toEqual([{ size: PAD_SIZES.l, reset: false }]);

    cleanup();
    await show();
    expect(button(/^B：0/)).toBeTruthy();
    expect(screen.getByRole<HTMLInputElement>("radio", { name: "大" }).checked).toBe(true);
    await click("打开虚拟手柄");
    expect(backend.sent("pad_open")).toMatchObject([{ size: PAD_SIZES.l, config: sent.at(-1)!.config }]);
  });

  // 刚打开或正在切换模式时已经是暂停的，但接下来后端会自动接管键盘，所以也要说。
  const TAKING: [string, Partial<PadView>][] = [
    ["键盘归主机", { open: true, grab: "keys", notice: null }],
    ["键鼠归主机", { open: true, grab: "all", notice: null }],
    ["刚打开", { open: true, grab: "paused", notice: null }],
    ["正在切换模式", { open: true, grab: "paused", notice: "operating" }],
  ];

  it.each(TAKING)("等着按下新键位时先取回键盘：%s", async (_, state) => {
    await show();
    await click(/^B：/);
    await click("取消");
    expect(backend.names(), "悬浮窗没有打开").toEqual([]);
    await backend.pushPad(state);
    await click(/^B：/);
    expect(backend.calls).toEqual([["pad_pause", { notice: "typing" }]]);
  });

  it.each(TAKING)("要在输入框里打字时先取回键盘，输入框本来就有焦点也一样：%s", async (_, state) => {
    const catalog = { fileName: "a.json", catalogId: "a", catalogVersion: "1", recipeCount: 0, entries: [] };
    const files = { workspace: { catalog, blueprint: null }, editor: { catalog: null, blueprint: null } };
    await show(READY, "materials", { get_snapshot: () => files });
    const field = await screen.findByRole("searchbox");
    const pausedBy = async (target: Element) => {
      await backend.pushPad(state);
      backend.calls.length = 0;
      await userEvent.click(target);
      return new Set(backend.calls.map((call) => JSON.stringify(call)));
    };
    await userEvent.click(field);
    expect(backend.names(), "悬浮窗没有打开").toEqual([]);
    field.blur();
    const typing = new Set([JSON.stringify(["pad_pause", { notice: "typing" }])]);
    expect(await pausedBy(field)).toEqual(typing);
    // 单击悬浮窗继续不会拿走主窗口的焦点，再单击这个输入框也不会再触发 focus。
    expect(document.activeElement).toBe(field);
    expect(await pausedBy(field)).toEqual(typing);
    expect(await pausedBy(screen.getByRole("checkbox"))).toEqual(new Set());
    expect(await pausedBy(screen.getByRole("heading", { level: 1 }))).toEqual(new Set());
  });

  it("鼠标归主机时每秒几十次的移动不惊动主窗口", async () => {
    await show();
    await backend.pushPad({ open: true, grab: "all" });
    let changes = 0;
    pad.subscribe(() => changes++);
    for (let step = 1; step <= 50; step++) await emit("pad", backend.setPad({ moved: { x: step, y: -step }, beat: step }));
    expect(changes).toBe(0);
    await backend.pushPad({ grab: "keys", notice: "mouseIdle" });
    expect(changes).toBe(1);
  });

  it("单击画面开始操作，已经在操作或还没打开时没有反应", async () => {
    await show();
    const capture: CaptureView = { version: 5, generation: 1, phase: "live", source: "obsWindow", error: null, unreleased: false };
    await act(() => emit("capture", capture));
    const picture = screen.getByLabelText("主机画面");
    const grab = async (state: Partial<PadView>, mode: GamepadView["mode"]) => {
      await backend.push({ mode });
      await backend.pushPad(state);
      backend.calls.length = 0;
      fireEvent.click(picture);
      const hint = screen.queryByText(/^单击画面/) !== null;
      const asked = backend.sent("pad_enter").map((args) => args.grab);
      expect(hint).toBe(asked.length > 0);
      return asked;
    };
    expect(await grab({ open: false, grab: "paused" }, "pointer")).toEqual([]);
    expect(await grab({ open: true, grab: "paused" }, "pointer")).toEqual(["all"]);
    expect(await grab({ open: true, grab: "keys" }, "pointer")).toEqual(["all"]);
    expect(await grab({ open: true, grab: "all" }, "pointer")).toEqual([]);
    expect(await grab({ open: true, grab: "paused" }, "gamepad")).toEqual(["keys"]);
    expect(await grab({ open: true, grab: "keys" }, "gamepad")).toEqual([]);
    await backend.push({ occupied: true });
    expect(await grab({ open: true, grab: "paused" }, "gamepad")).toEqual([]);
  });
});

describe("悬浮窗", () => {
  const show = async (view: GamepadView = READY, state: Partial<PadView> = KEYS) => {
    backend = new FakeBackend("pad");
    backend.setGamepad(view);
    backend.setPad(state);
    const devices = new DeviceController({ follow: true });
    session = new GamepadSession(devices);
    await devices.started;
    render(
      <StrictMode>
        <FloatingPad session={session} pad={new PadOverlay()} />
      </StrictMode>,
    );
    await waitFor(() => expect(backend.names()).toContain("pad_ready"));
    await act(async () => {});
  };
  const root = () => document.querySelector<HTMLElement>(".pl-pad")!;

  it("画出来以后才告诉后端一次，然后显示后端的状态", async () => {
    await show();
    expect(backend.names()).toEqual(["pad_ready"]);
    expect(screen.getByText("键盘归主机")).toBeTruthy();
    await backend.push({ held: { ...READY.held!, buttons: ["a"] } });
    expect(screen.getByRole("img", { name: "A" })).toBeTruthy();
    await backend.pushPad(padViews.away as PadView);
    expect(screen.getByRole("alert").textContent).toMatch(/刚才锁屏/);
    await backend.pushPad(padViews.lost as PadView);
    expect(screen.getByText("键鼠已还给电脑")).toBeTruthy();
    expect(screen.getByRole("alert").textContent).toMatch(/收不到键盘和鼠标/);
  });

  it("后端每问一次就回应一次，迟到的旧状态不理会", async () => {
    await show();
    const asked = () => backend.sent("pad_alive").length;
    const old = backend.pad;
    for (let beat = 1; beat <= 3; beat++) {
      await backend.pushPad({ beat });
      expect(asked()).toBe(beat);
      // 只是移动不用回应。
      await backend.pushPad({ moved: { x: beat, y: 0 } });
      expect(asked()).toBe(beat);
    }
    await backend.pushPad({ grab: "paused" });
    await act(() => emit("pad", old));
    expect(asked()).toBe(3);
    expect(screen.getByText("已暂停")).toBeTruthy();
  });

  it("载入期间已经关闭时，不留下空窗口", async () => {
    await show(READY, { open: false });
    expect(backend.names()).toEqual(["pad_ready", "pad_close"]);
  });

  it("手势和按钮都转达给后端", async () => {
    await show();
    backend.calls.length = 0;
    const press = (which: number) => {
      const at = { pointerId: 1, button: which, screenX: 10, screenY: 10 };
      fireEvent.pointerDown(root(), at);
      fireEvent.pointerUp(root(), at);
    };
    press(0);
    press(2);
    press(1);
    fireEvent.pointerEnter(root());
    await click("打开主窗口");
    await click("急停");
    const calls = backend.calls.filter(([name]) => name !== "pad_drag");
    expect(calls).toEqual([
      ["pad_enter", { grab: "paused" }],
      ["pad_place", { size: PAD_SIZES.m, reset: true }],
      ["pad_close", {}],
      ["show_main", {}],
      ["gamepad_end", { emergency: true }],
      ["gamepad_ended", {}],
    ]);
  });

  /** 后端移动窗口时才取光标的位置，所以只要最后一次移动之后还有一次请求，窗口就停在光标处。 */
  it("拖动得再快，请求也不积压，最后停在光标处", async () => {
    let cursor = 0;
    let window = 0;
    const waiting: (() => void)[] = [];
    await show();
    let most = 0;
    backend.replies.pad_drag = ({ start }) =>
      new Promise<void>((resolve) => {
        most = Math.max(most, waiting.length + 1);
        waiting.push(() => {
          if (!start) window = cursor;
          resolve();
        });
      });
    const at = (x: number) => ({ pointerId: 1, button: 0, screenX: x, screenY: 0 });
    const settle = async () => {
      await act(async () => {});
      waiting.shift()?.();
      await act(async () => {});
    };
    fireEvent.pointerDown(root(), at(0));
    for (let x = 1; x <= 200; x++) {
      cursor = x;
      fireEvent.pointerMove(root(), at(x));
      if (x % 17 === 0) await settle();
    }
    fireEvent.pointerUp(root(), at(200));
    const during = backend.sent("pad_drag").length;
    while (waiting.length > 0) await settle();
    expect(window).toBe(200);
    expect(most).toBe(1);
    expect(during).toBeLessThan(20);
    expect(backend.sent("pad_drag")[0]).toEqual({ start: true });
    expect(backend.sent("pad_drag").slice(1).every((args) => args.start === false)).toBe(true);
    // 拖动不算单击。
    expect(backend.names()).not.toContain("pad_enter");
  });

  it("停在哪里都记住，主窗口下次就从那里打开", async () => {
    await show();
    await act(() => emit("tauri://move", { x: -300, y: 80 }));
    expect(localStorage.getItem("pokoloom.pad.place")).toBe("[-300,80]");
  });

  it("主窗口换了大小和主题，悬浮窗跟着变", async () => {
    await show();
    expect(root().dataset.size).toBe("m");
    expect(document.documentElement.dataset.theme).toBe("dark");
    localStorage.setItem("pokoloom.pad", JSON.stringify({ ...DEFAULT_SETTINGS, size: "s" }));
    localStorage.setItem("pokoloom.theme", "light");
    act(() => void window.dispatchEvent(new StorageEvent("storage")));
    expect(root().dataset.size).toBe("s");
    expect(document.documentElement.dataset.theme).toBe("light");
    await click("急停");
    fireEvent.pointerDown(root(), { pointerId: 1, button: 2 });
    fireEvent.pointerUp(root(), { pointerId: 1, button: 2 });
    expect(backend.sent("pad_place")).toEqual([{ size: PAD_SIZES.s, reset: true }]);
  });

  it("设备没有的键画成虚线，断线后也不变", async () => {
    await show(EASYCON_READY);
    const missing = () => document.querySelectorAll("[data-missing]").length;
    expect(missing()).toBe(5);
    await backend.push(EASYCON_LOST);
    expect(missing()).toBe(5);
    expect(screen.getByRole("alert").textContent).toMatch(/按键很可能还按着/);
  });
});
