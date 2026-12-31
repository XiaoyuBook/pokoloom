import { DEFAULT_SETTINGS, GamepadSession, KEY_CODES, PAD_SIZES, toConfig } from "@pokoloom/virtual-gamepad";
import { emit } from "@tauri-apps/api/event";
import { clearMocks } from "@tauri-apps/api/mocks";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { StrictMode } from "react";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { App } from "../App";
import { FloatingPad } from "../components/FloatingPad";
import padViews from "./fixtures/pad.json";
import { EASYCON_LOST, EASYCON_READY, FakeBackend, KEYS, LOST, READY } from "../test/backend";
import { film, lead, letter, openLetter, openSheet, swap, ticket } from "../test/desktop";
import { CaptureController } from "./capture";
import { DeviceController } from "./controller";
import { PadController, PadOverlay } from "./pad";
import type { CaptureView, GamepadView, PadView } from "./types";

let backend: FakeBackend;
let session: GamepadSession;

beforeEach(() => {
  vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  localStorage.clear();
});
afterEach(() => {
  cleanup();
  session?.dispose();
  vi.useRealTimers();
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
  const show = async (view: GamepadView = READY, replies: FakeBackend["replies"] = {}) => {
    backend = new FakeBackend();
    backend.setGamepad(view);
    Object.assign(backend.replies, replies);
    const devices = new DeviceController();
    session = new GamepadSession(devices);
    pad = new PadController();
    await devices.started;
    render(<App gamepad={session} devices={devices} pad={pad} capture={new CaptureController()} />);
  };
  /** 右下角：手柄、急停，还有打不开时的说明。编辑器也有自己的警告，不能只按角色找。 */
  const hand = () => within(document.querySelector<HTMLElement>(".pl-app-hand")!);
  const padButton = () => hand().getByRole<HTMLButtonElement>("button", { name: /^(手柄|正在打开|Esc 关闭)$/ });
  const stopButton = () => hand().getByRole<HTMLButtonElement>("button", { name: /^急停/ });
  const slip = () => hand().queryByRole("alert");
  /** 设备信纸里选浮窗大小的那几个按钮。 */
  const size = (name: string) => within(screen.getByRole("group", { name: "浮窗大小" })).getByRole("button", { name });
  const isPressed = (button: HTMLElement) => button.getAttribute("aria-pressed") === "true";
  const press = (key: string) => userEvent.keyboard(key);
  /** 按住 Esc 一小会儿。系统会接着发同一个键，不能因此一路关下去。 */
  const holdEscape = () => {
    const key = { key: "Escape", code: "Escape" };
    for (const repeat of [false, true, true]) fireEvent.keyDown(document.activeElement!, { ...key, repeat });
    fireEvent.keyUp(document.activeElement!, key);
  };

  it("浏览器里打不开，点手柄时说明要用桌面软件；键位照样可以看和改", async () => {
    session = new GamepadSession(new DeviceController());
    render(<App gamepad={session} pad={new PadController()} capture={new CaptureController()} />);
    expect(padButton().getAttribute("aria-description")).toMatch(/浏览器里不能打开/);
    await userEvent.click(padButton());
    expect(within(letter()!).getByText("浮窗在浏览器里打不开，需要桌面软件。")).toBeTruthy();
    expect(isPressed(padButton())).toBe(false);
    expect(slip()).toBeNull();
    await openSheet("keys");
    await click(/^A：/);
    await press("u");
    expect(button(/^A：/).textContent).toContain("U");
    expect(localStorage.getItem("pokoloom.pad")).toContain("KeyU");
  });

  it("手柄没有悬停提示，免得弹出来压住旁边的急停；说明只念给读屏软件", async () => {
    await show(LOST);
    const says = () => {
      expect(padButton().title).toBe("");
      return padButton().getAttribute("aria-description");
    };
    expect(says()).toBe("连上设备后，点一下就能操作主机");
    await backend.ready();
    expect(says()).toBe("打开虚拟手柄，用键盘操作主机");
    await backend.pushPad({ open: true, grab: "keys" });
    expect(says()).toBe("关闭虚拟手柄（Esc）");
  });

  it("连上设备后点一下手柄就打开；带上键位、大小和上次的位置，不会连开两次；开着时再点一下关闭", async () => {
    localStorage.setItem("pokoloom.pad.place", "[-1200,340]");
    await show(LOST);
    await userEvent.click(padButton());
    expect(backend.names()).toEqual([]);
    expect(within(letter()!).getByText("连上后，点右下角的「手柄」弹出浮窗。")).toBeTruthy();
    await backend.ready();
    let opened!: (value: unknown) => void;
    backend.replies.pad_open = () => new Promise((resolve) => (opened = resolve));
    await userEvent.dblClick(padButton());
    expect(padButton().disabled).toBe(true);
    expect(isPressed(padButton())).toBe(false);
    void pad.open();
    expect(backend.sent("pad_open")).toEqual([
      { config: toConfig(DEFAULT_SETTINGS), size: PAD_SIZES.m, place: [-1200, 340] },
    ]);
    await act(async () => opened(undefined));
    await backend.pushPad({ open: true, grab: "keys" });
    expect(isPressed(padButton())).toBe(true);
    expect(screen.getByText("浮窗已打开：键盘归主机。")).toBeTruthy();
    expect(within(screen.getByLabelText("在浮窗上")).getByText("暂停或继续")).toBeTruthy();
    await userEvent.click(padButton());
    expect(backend.names()).toEqual(["pad_open", "pad_close"]);
    await backend.pushPad({ open: false, grab: "paused" });
    expect(isPressed(padButton())).toBe(false);
  });

  it.each<[string, Partial<GamepadView>]>([
    ["还没连接", { connection: "disconnected", capabilities: null }],
    ["正在连接", { connection: "connecting", capabilities: null }],
    ["急停之后", { connection: "stopped", capabilities: null }],
    ["自动施工占用时", { occupied: true }],
  ])("%s点手柄，抽出设备信纸，不去开浮窗", async (_, state) => {
    await show();
    await backend.push(state);
    await userEvent.click(padButton());
    expect(letter()!.contains(screen.getByRole("group", { name: "控制方式" }))).toBe(true);
    // 已经开着的不会收回去。
    await userEvent.click(padButton());
    await openSheet("keys");
    await userEvent.click(padButton());
    expect(letter()!.contains(screen.getByRole("group", { name: "控制方式" }))).toBe(true);
    expect(isPressed(padButton())).toBe(false);
    expect(backend.names()).toEqual([]);
  });

  it("急停没有送到、连接还在时，点手柄也不会再打开浮窗", async () => {
    await show();
    backend.replies.gamepad_ended = () => "unconfirmed";
    await userEvent.click(stopButton());
    await waitFor(() => expect(stopButton().getAttribute("aria-busy")).toBe("false"));
    expect(session.getView().controller.connection).toBe("connected");
    await userEvent.click(padButton());
    expect(within(letter()!).getByRole("button", { name: "重新连接" })).toBeTruthy();
    expect(backend.names()).not.toContain("pad_open");
  });

  it("设备信纸上写的用法，跟着控制方式变", async () => {
    await show();
    await openLetter("device");
    const usage = () => within(letter()!).getByText(/键盘还给电脑。$/).textContent;
    const click = () => within(screen.getByLabelText("在浮窗上")).getAllByRole("definition")[0]!.textContent;
    expect(usage()).not.toContain("Tab");
    await backend.push({ mode: "pointer" });
    expect(usage()).toContain("按 Tab 或单击浮窗，再把鼠标也交给主机。");
    await backend.pushPad({ open: true, grab: "keys" });
    expect(click()).toBe("把鼠标交给主机");
    await backend.push({ mode: "gamepad" });
    expect(click()).toBe("暂停或继续");
  });

  it("浮窗开着时设备断了，点一下手柄仍是关闭浮窗", async () => {
    await show();
    await backend.pushPad({ open: true, grab: "paused", notice: "notConnected" });
    await backend.push(LOST);
    expect(isPressed(padButton())).toBe(true);
    await userEvent.click(padButton());
    expect(backend.names()).toEqual(["pad_close"]);
    expect(letter()).toBeNull();
  });

  it.each(["", "null", "[1]", '["a",2]', "[1.5,2]", "{}", "坏的"])("上次的位置是 %j 时，由后端决定放哪里", async (saved) => {
    localStorage.setItem("pokoloom.pad.place", saved);
    await show();
    await userEvent.click(padButton());
    expect(backend.sent("pad_open")).toMatchObject([{ place: null }]);
  });

  it("打不开时在按钮旁说明原因和办法，不影响急停；「知道了」收起，再试会重新说明", async () => {
    await show();
    let fail!: (code: string) => void;
    backend.replies.pad_open = () => new Promise((_, reject) => (fail = reject));
    const attempt = async () => {
      await userEvent.click(padButton());
      expect(slip(), "正在重试时不留着上一次的").toBeNull();
      await act(async () => fail("pad_input_failed"));
      expect(slip()!.textContent).toMatch(/不能接管键盘和鼠标.*安全软件/);
    };
    await attempt();
    expect(document.body.textContent).not.toContain("pad_input_failed");
    expect([isPressed(padButton()), padButton().disabled]).toEqual([false, false]);
    await attempt();
    await userEvent.click(within(slip()!).getByRole("button", { name: "知道了" }));
    expect(slip()).toBeNull();
    // 看过的那一次收起了，下一次同样的原因还要说。
    await attempt();
    expect(stopButton().disabled).toBe(false);
    await userEvent.click(stopButton());
    expect(backend.sent("gamepad_end")).toEqual([{ emergency: true }]);
    expect(slip()).toBeTruthy();

    // 重新连上，这回打开了。
    await backend.push({ connection: "stopped", capabilities: null });
    await backend.ready();
    delete backend.replies.pad_open;
    await userEvent.click(padButton());
    expect(backend.sent("pad_open")).toHaveLength(4);
    expect(slip()).toBeNull();
  });

  it("改键位和大小立即用到浮窗上，下次启动还在", async () => {
    await show();
    await backend.pushPad({ open: true, grab: "paused" });
    await openSheet("keys");
    await click(/^B：/);
    await press("{F1}");
    expect(screen.getByText(/这个键要留给电脑/)).toBeTruthy();
    await press("0");
    await openLetter("device");
    await userEvent.click(size("大"));
    const sent = backend.sent("pad_configure") as { config: { keyboard: [string, string][] } }[];
    expect(sent.at(-1)!.config.keyboard).toContainEqual(["Digit0", "b"]);
    expect(backend.sent("pad_place")).toMatchObject([{ size: PAD_SIZES.l }]);

    cleanup();
    await show();
    await openSheet("keys");
    expect(button(/^B：0/)).toBeTruthy();
    await openLetter("device");
    expect(["小", "中", "大"].map((name) => isPressed(size(name)))).toEqual([false, false, true]);
    await userEvent.click(padButton());
    expect(backend.sent("pad_open")).toMatchObject([{ size: PAD_SIZES.l, config: sent.at(-1)!.config }]);
  });

  it.each([
    ["用户拖到了别处，留在那里", "[-1200,340]", false],
    ["没有拖动过，仍弹在「手柄」按钮上面", "null", true],
  ])("开着时换大小：%s", async (_, saved, reset) => {
    localStorage.setItem("pokoloom.pad.place", saved);
    await show();
    await backend.pushPad({ open: true, grab: "paused" });
    await openLetter("device");
    await userEvent.click(size("大"));
    expect(backend.sent("pad_place")).toEqual([{ size: PAD_SIZES.l, reset }]);
  });

  it("有一次设置没用上，后来用上了，就不再留着那句失败", async () => {
    await show();
    await openLetter("device");
    backend.replies.pad_configure = () => Promise.reject("internal");
    await userEvent.click(size("大"));
    await waitFor(() => expect(slip()).not.toBeNull());
    delete backend.replies.pad_configure;
    await userEvent.click(size("小"));
    await waitFor(() => expect(slip()).toBeNull());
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
    await openSheet("keys");
    await click(/^B：/);
    await click("取消");
    expect(backend.names(), "浮窗没有打开").toEqual([]);
    await backend.pushPad(state);
    await click(/^B：/);
    expect(backend.calls).toEqual([["pad_pause", { notice: "typing" }]]);
  });

  it.each(TAKING)("要在输入框里打字时先取回键盘，输入框本来就有焦点也一样：%s", async (_, state) => {
    const catalog = { fileName: "a.json", catalogId: "a", catalogVersion: "1", recipeCount: 0, entries: [] };
    const files = { workspace: { catalog, blueprint: null }, editor: { catalog: null, blueprint: null } };
    await show(READY, { get_snapshot: () => files });
    // 目录载入以后，票签才换成蓝图。
    await screen.findByText("还没有保存成文件");
    await openSheet("catalog");
    const field = within(letter()!).getByRole("searchbox");
    const pausedBy = async (target: Element) => {
      await backend.pushPad(state);
      backend.calls.length = 0;
      await userEvent.click(target);
      return new Set(backend.calls.map((call) => JSON.stringify(call)));
    };
    await userEvent.click(field);
    expect(backend.names(), "浮窗没有打开").toEqual([]);
    field.blur();
    const typing = new Set([JSON.stringify(["pad_pause", { notice: "typing" }])]);
    expect(await pausedBy(field)).toEqual(typing);
    // 单击浮窗继续不会拿走主窗口的焦点，再单击这个输入框也不会再触发 focus。
    expect(document.activeElement).toBe(field);
    expect(await pausedBy(field)).toEqual(typing);
    field.blur();
    await backend.pushPad(state);
    backend.calls.length = 0;
    act(() => field.focus());
    expect(backend.names(), "用键盘移进来").toEqual(["pad_pause"]);
    expect(await pausedBy(within(letter()!).getByRole("checkbox"))).toEqual(new Set());
    expect(await pausedBy(within(letter()!).getByRole("heading", { level: 2 }))).toEqual(new Set());
  });

  it("取状态期间收到的推送，不会被较旧的答复盖掉", async () => {
    let answer!: (view: PadView) => void;
    await show(READY, { pad_state: () => new Promise((resolve) => (answer = resolve)) });
    const old = backend.pad;
    await waitFor(() => expect(answer).toBeTruthy());
    await backend.pushPad({ open: true, grab: "keys" });
    await act(async () => answer(old));
    // 浮窗开着。写成没开，再点就关不掉它，Esc 也不管用。
    expect(isPressed(padButton())).toBe(true);
    await userEvent.click(padButton());
    expect(backend.names()).toEqual(["pad_close"]);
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

  const LIVE: CaptureView = { version: 5, generation: 1, phase: "live", source: "obsWindow", error: null, unreleased: false };
  const watching = () => waitFor(() => expect(ticket("picture").textContent).toContain("正在采集"));

  it("单击铺满的画面开始操作，已经在操作或还没打开时没有反应；单击小图只是互换", async () => {
    await show(READY, { capture_frame: film() });
    await act(() => emit("capture", LIVE));
    await watching();
    const picture = screen.getByLabelText("主机画面");
    await backend.pushPad({ open: true, grab: "paused" });
    expect(screen.queryByText(/^单击画面/)).toBeNull();
    fireEvent.click(picture);
    await click("让游戏画面做主角");
    expect(lead()).toBe("game");
    expect(backend.names()).toEqual([]);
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

  it("游戏铺满时，画面底下写着键盘归谁；键盘归主机时才列键位，列的是正在用的那套", async () => {
    await show(LOST, { capture_frame: () => new ArrayBuffer(0) });
    const capture: CaptureView = { version: 5, generation: 1, phase: "live", source: "obsWindow", error: null, unreleased: false };
    await act(() => emit("capture", capture));
    await swap();
    const foot = () => within(document.querySelector<HTMLElement>(".pl-app-foot")!);
    const keys = () => {
      const list = foot().queryByLabelText("键位");
      return list && [...list.children].map((row) => `${row.querySelector("dd")!.textContent} ${row.querySelector("dt")!.textContent}`);
    };
    expect(foot().getByRole("status").textContent).toBe("连上设备，就能在这里操作主机。");
    await backend.ready();
    expect(foot().getByRole("status").textContent).toBe("点「手柄」，用键盘操作主机。");
    expect(keys()).toBeNull();
    await backend.pushPad({ open: true, grab: "keys" });
    expect(foot().getByRole("status").textContent).toBe("键盘归主机");
    expect(keys()).toEqual(["左摇杆 W A S D", "右摇杆 ↑ ← ↓ →", "A L", "B K", "X I", "Y J"]);
    await backend.push({ mode: "pointer" });
    expect(keys()!.slice(2)).toEqual(["A E", "B Q", "X R", "Y F"]);
    // 没有设键的不列。
    await openSheet("keys");
    await click(/^A：/);
    await click("清除");
    expect(keys()!.slice(2)).toEqual(["B Q", "X R", "Y F"]);
    // 画面停了，看不到按下去的结果。
    await act(() => emit("capture", { ...capture, version: 6, phase: "stalled" }));
    expect(foot().getByRole("status").textContent).toBe("画面已停，先不要继续操作。");
    expect(keys()).toBeNull();
    await act(() => emit("capture", { ...capture, version: 7 }));
    expect(keys()).not.toBeNull();
    // 键盘还给了电脑，这些键就不归主机了。
    await backend.pushPad({ grab: "paused" });
    expect(keys()).toBeNull();
  });

  it("画面底下的说明，写的是单击以后真会做的事", async () => {
    await show(READY, { capture_frame: film() });
    await act(() => emit("capture", LIVE));
    await watching();
    await click("让游戏画面做主角");
    await backend.pushPad({ open: true, grab: "paused" });
    expect(screen.getByText(/^单击画面/).textContent).toBe("单击画面继续操作。");
    await backend.push({ mode: "pointer" });
    expect(screen.getByText(/^单击画面/).textContent).toBe("单击画面，把鼠标交给主机。");
  });

  // 这时底下写着「先不要继续操作」，看不到主机在做什么。
  it.each(["stalled", "failed"] as const)("画面停了（%s），单击它不会把键盘交给主机，恢复以后才行", async (phase) => {
    await show(READY, { capture_frame: film() });
    await backend.pushPad({ open: true, grab: "paused" });
    let version = 5;
    const enter = async (view: Partial<CaptureView>) => {
      await act(() => emit("capture", { ...LIVE, version: ++version, ...view }));
      if (view.phase === "live") await watching();
      if (lead() === "island") await click("让游戏画面做主角");
      backend.calls.length = 0;
      fireEvent.click(screen.getByLabelText("主机画面"));
      return [backend.names(), screen.queryByText(/^单击画面/) !== null];
    };
    expect(await enter({ phase: "live" })).toEqual([["pad_enter"], true]);
    expect(await enter({ phase, error: phase === "failed" ? "frames_stopped" : null })).toEqual([[], false]);
    expect(await enter({ phase: "live", generation: 2 })).toEqual([["pad_enter"], true]);
  });

  it("后端说有画面了，但第一帧还没画出来时，单击它也不会把键盘交给主机", async () => {
    await show(READY, { capture_frame: () => new Promise(() => {}) });
    await backend.pushPad({ open: true, grab: "paused" });
    await act(() => emit("capture", LIVE));
    await click("让游戏画面做主角");
    backend.calls.length = 0;
    fireEvent.click(screen.getByLabelText("主机画面"));
    expect(backend.names()).toEqual([]);
    expect(screen.queryByText(/^单击画面/)).toBeNull();
  });

  it("浮窗开着、键盘在电脑这边时，按一下 Esc 关掉浮窗，岛那边收不到这一下，也不急停", async () => {
    await show();
    const passed = vi.fn();
    document.addEventListener("keydown", passed);
    onTestFinished(() => document.removeEventListener("keydown", passed));
    await press("{Escape}");
    expect(backend.names(), "浮窗没有打开").toEqual([]);
    expect(passed).toHaveBeenCalledTimes(1);
    await backend.pushPad({ open: true, grab: "paused", notice: "typing" });
    await press("{Escape}");
    expect(backend.names()).toEqual(["pad_close"]);
    expect(passed).toHaveBeenCalledTimes(1);
  });

  it("用 Esc 关浮窗时一直按着，满一秒照样急停", async () => {
    await show();
    await backend.pushPad({ open: true, grab: "paused" });
    vi.useFakeTimers();
    fireEvent.keyDown(document.body, { key: "Escape" });
    await backend.pushPad({ open: false });
    act(() => void vi.advanceTimersByTime(999));
    expect(backend.names()).toEqual(["pad_close"]);
    expect(stopButton().dataset.holding).toBeTruthy();
    act(() => void vi.advanceTimersByTime(1));
    expect(backend.sent("gamepad_end")).toEqual([{ emergency: true }]);
  });

  it.each(["里面", "外面"])("信纸开着时 Esc 先收信纸，再按才关浮窗：焦点在信纸%s", async (where) => {
    await show();
    await backend.pushPad({ open: true, grab: "paused" });
    await openLetter("device");
    if (where === "外面") await userEvent.click(screen.getByRole("application"));
    expect(letter()!.contains(document.activeElement)).toBe(where === "里面");
    holdEscape();
    expect(letter()).toBeNull();
    expect(backend.names()).toEqual([]);
    await press("{Escape}");
    expect(backend.names()).toEqual(["pad_close"]);
  });

  it("在浮窗里按住 Esc 时，主窗口的急停按钮和设备信纸也看得出来，但不重复发急停", async () => {
    await show();
    await openLetter("device");
    await backend.pushPad({ open: true, grab: "keys" });
    expect(stopButton().dataset.holding).toBeUndefined();
    await backend.pushPad(padViews.stopping as PadView);
    expect(stopButton().dataset.holding).toBeTruthy();
    expect(within(letter()!).getByText("浮窗已打开：按住急停。")).toBeTruthy();
    await backend.pushPad({ stopping: false });
    expect(stopButton().dataset.holding).toBeUndefined();
    expect(backend.names()).toEqual([]);
  });

  it("两种控制方式各有一套键位：键位图上是正在用的那套，改的也是它", async () => {
    await show();
    await openSheet("keys");
    expect(within(letter()!).getByText("只用键盘时")).toBeTruthy();
    expect(button(/^A：/).getAttribute("aria-label")).toBe("A：L，点击修改");
    await backend.push({ mode: "pointer" });
    expect(within(letter()!).getByText("用键盘和鼠标时")).toBeTruthy();
    expect(button(/^A：/).getAttribute("aria-label")).toBe("A：E，点击修改");
    await click(/^A：/);
    await press("u");
    expect(button(/^A：/).getAttribute("aria-label")).toBe("A：U，点击修改");
    await backend.push({ mode: "gamepad" });
    expect(button(/^A：/).getAttribute("aria-label")).toBe("A：L，点击修改");
  });

  it("录新键位时按 F 是在选键，不互换主次；F 已经有用时先问", async () => {
    await show();
    await openSheet("keys");
    await click(/^B：/);
    await press("f");
    expect(screen.getByText("F 正用来按「ZL」。改给「B」后，那里就空着了。")).toBeTruthy();
    expect(button(/^B：/).getAttribute("aria-label")).toBe("B：K，点击修改");
    await click("改给「B」");
    expect(button(/^B：/).getAttribute("aria-label")).toBe("B：F，点击修改");
    expect(button(/^ZL：/).getAttribute("aria-label")).toBe("ZL：未设置，点击修改");
    // 空出来以后，按下就设好。
    await click(/^B：/);
    await click("清除");
    await click(/^X：/);
    await press("f");
    expect(button(/^X：/).getAttribute("aria-label")).toBe("X：F，点击修改");
    expect(lead()).toBe("island");
    // 没在录的时候，F 才是互换。
    await swap();
    expect(lead()).toBe("game");
    expect(button(/^X：/).getAttribute("aria-label")).toBe("X：F，点击修改");
  });

  it.each([
    ["正在等按键", "", /^请按下给「B」用的键/],
    ["正在问要不要换", "f", /^F 正用来按「ZL」/],
  ])("录新键位时按 Esc 只取消录制，再按才依次收起信纸、关掉浮窗：%s", async (_, key, question) => {
    await show();
    await backend.pushPad({ open: true, grab: "paused" });
    await openSheet("keys");
    await click(/^B：/);
    if (key) await press(key);
    expect(screen.getByText(question)).toBeTruthy();
    backend.calls.length = 0;
    holdEscape();
    expect(screen.queryByText(question)).toBeNull();
    expect(button(/^B：/).getAttribute("aria-label")).toBe("B：K，点击修改");
    expect(backend.names()).toEqual([]);
    await press("{Escape}");
    expect(letter()).toBeNull();
    expect(backend.names()).toEqual([]);
    await press("{Escape}");
    expect(backend.names()).toEqual(["pad_close"]);
  });

  it("录新键位时点过信纸外面，按 Esc 也只取消录制", async () => {
    await show();
    await openSheet("keys");
    await click(/^B：/);
    await userEvent.click(screen.getByRole("application"));
    expect(screen.getByText(/^请按下给「B」用的键/)).toBeTruthy();
    await press("{Escape}");
    expect(letter()).toBeTruthy();
    expect(screen.queryByText(/^请按下给/)).toBeNull();
  });

  it("录新键位时按住 Esc 满一秒照样急停", async () => {
    await show();
    await openSheet("keys");
    await click(/^B：/);
    vi.useFakeTimers();
    fireEvent.keyDown(button(/^B：/), { key: "Escape", code: "Escape" });
    act(() => void vi.advanceTimersByTime(1000));
    expect(backend.sent("gamepad_end")).toEqual([{ emergency: true }]);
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

  it("一说画好了后端就会接管键盘，这个变化不会漏掉", async () => {
    backend = new FakeBackend("pad");
    backend.setGamepad(READY);
    backend.setPad({ ...KEYS, grab: "paused" });
    // 后端先答复，紧接着就推送「键盘归主机」。
    backend.replies.pad_ready = () => {
      const answer = backend.pad;
      void emit("pad", backend.setPad({ grab: "keys" }));
      return answer;
    };
    const devices = new DeviceController({ follow: true });
    session = new GamepadSession(devices);
    await devices.started;
    render(<FloatingPad session={session} pad={new PadOverlay()} />);
    expect(await screen.findByText("键盘归主机")).toBeTruthy();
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

  it("松手以后，悬浮窗不再跟着鼠标走", async () => {
    await show();
    const answers: (() => void)[] = [];
    backend.replies.pad_drag = () => new Promise<void>((resolve) => answers.push(resolve));
    const at = (x: number) => ({ pointerId: 1, button: 0, screenX: x, screenY: 0 });
    fireEvent.pointerDown(root(), at(0));
    for (let x = 1; x <= 200; x++) fireEvent.pointerMove(root(), at(x));
    fireEvent.pointerUp(root(), at(200));
    // 每个请求都把窗口挪到光标此刻的位置。除了开头的一次，松手后最多再挪一次。
    do {
      answers.shift()?.();
      await act(async () => {});
    } while (answers.length > 0);
    expect(backend.sent("pad_drag")).toEqual([{ start: true }, { start: false }]);
  });

  it("有一次没挪成，后面照样拖得动", async () => {
    await show();
    const drag = async () => {
      fireEvent.pointerDown(root(), { pointerId: 1, button: 0, screenX: 0, screenY: 0 });
      fireEvent.pointerMove(root(), { pointerId: 1, button: 0, screenX: 50, screenY: 0 });
      fireEvent.pointerUp(root(), { pointerId: 1, button: 0, screenX: 50, screenY: 0 });
      await act(async () => {});
    };
    backend.replies.pad_drag = () => Promise.reject("internal");
    await drag();
    backend.calls.length = 0;
    delete backend.replies.pad_drag;
    await drag();
    expect(backend.sent("pad_drag")).toEqual([{ start: true }, { start: false }]);
  });

  // 反例：拖过一次以后，主窗口挪动时悬浮窗给急停让位，让到的地方盖掉了用户拖好的位置。
  it("拖过以后窗口再自己挪，记住的还是用户拖到的地方", async () => {
    await show();
    const saved = () => JSON.parse(localStorage.getItem("pokoloom.pad.place") ?? "null");
    // 后端把窗口挪到光标处，系统随即说窗口动了。
    backend.replies.pad_drag = ({ start }) => {
      if (start) return null;
      emit("tauri://move", { x: -300, y: 80 });
      return [-300, 80];
    };
    const at = (x: number) => ({ pointerId: 1, button: 0, screenX: x, screenY: 0 });
    fireEvent.pointerDown(root(), at(0));
    fireEvent.pointerMove(root(), at(50));
    fireEvent.pointerUp(root(), at(50));
    await act(async () => {});
    expect(saved()).toEqual([-300, 80]);
    // 主窗口挪了，悬浮窗让开急停；换大小时被屏幕边顶回来也是这样。
    await act(() => emit("tauri://move", { x: 640, y: 20 }));
    expect(saved()).toEqual([-300, 80]);
  });

  it("用户拖到哪里就记住哪里，下次从那里打开；窗口自己挪的不算，右键放回去就当没有拖过", async () => {
    await show();
    const saved = () => JSON.parse(localStorage.getItem("pokoloom.pad.place") ?? "null");
    /** 窗口自己挪了：系统只说它动了，后端没有回答过这个位置。 */
    const moved = async (x: number, y: number) => {
      await act(() => emit("tauri://move", { x, y }));
      return saved();
    };
    // 后端每挪一次，回答挪到了哪里。还没答的先攒着。
    const answers: (() => void)[] = [];
    let cursor = 0;
    backend.replies.pad_drag = ({ start }) => {
      const to = start ? null : [cursor, 80];
      return new Promise((resolve) => answers.push(() => resolve(to)));
    };
    const answer = async () => {
      await act(async () => {});
      answers.shift()?.();
      await act(async () => {});
    };
    const at = (x: number, button = 0) => ({ pointerId: 1, button, screenX: x, screenY: 0 });
    expect(await moved(10, 20), "刚弹出来").toBeNull();
    fireEvent.pointerDown(root(), at(0));
    await answer();
    expect(await moved(11, 20), "只是按下").toBeNull();
    cursor = -300;
    fireEvent.pointerMove(root(), at(50));
    await answer();
    expect(saved()).toEqual([-300, 80]);
    // 松手以后，最后一次移动可能才轮到。
    cursor = -301;
    fireEvent.pointerMove(root(), at(51));
    fireEvent.pointerUp(root(), at(51));
    await answer();
    expect(saved()).toEqual([-301, 80]);
    expect(await moved(640, 20), "松手以后自己挪的").toEqual([-301, 80]);

    // 放回去之前发出的移动，回答来晚了也不能又记上。
    cursor = -500;
    fireEvent.pointerDown(root(), at(0));
    await answer();
    fireEvent.pointerMove(root(), at(60));
    fireEvent.pointerUp(root(), at(60));
    await act(async () => {});
    expect(answers.length, "移动还没答").toBe(1);
    fireEvent.pointerDown(root(), at(0, 2));
    fireEvent.pointerUp(root(), at(0, 2));
    expect(saved()).toBeNull();
    await answer();
    expect(saved()).toBeNull();
    expect(await moved(900, 500)).toBeNull();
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

  it("只换大小、不换主题，悬浮窗也跟着变", async () => {
    await show();
    localStorage.setItem("pokoloom.pad", JSON.stringify({ ...DEFAULT_SETTINGS, size: "l" }));
    act(() => void window.dispatchEvent(new StorageEvent("storage", { key: "pokoloom.pad" })));
    expect(root().dataset.size).toBe("l");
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
