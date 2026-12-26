// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MOCK_EASYCON, MOCK_TWINJOY, MockControllerClient } from "../src/mock-client.ts";
import { GamepadSession } from "../src/session.ts";
import { DEFAULT_SETTINGS } from "../src/settings.ts";
import { VirtualGamepad } from "../src/VirtualGamepad.tsx";

let client: MockControllerClient;
let session: GamepadSession;

const settle = (ms = 0) => act(() => vi.advanceTimersByTimeAsync(ms));
const key = (name: string) => screen.getByRole("button", { name });
const down = (code: string, init: KeyboardEventInit = {}, target: Element = document.body) =>
  fireEvent.keyDown(target, { code, ...init });
const up = (code: string) => fireEvent.keyUp(document.body, { code });
const output = () => client.output();

async function open(device = client.getState().device) {
  client.setDevice(device);
  const ui = render(<><input aria-label="别处的输入框" /><VirtualGamepad session={session} /></>);
  fireEvent.click(key("连接"));
  await settle();
  return ui;
}

beforeEach(() => {
  vi.useFakeTimers();
  client = new MockControllerClient();
  session = new GamepadSession(client);
});
afterEach(() => {
  cleanup();
  session.dispose();
  vi.useRealTimers();
});

/** 同时用触屏、键盘和拖动摇杆按住，并锁定一个键。 */
async function holdEverything() {
  fireEvent.click(key("锁定按住"));
  down("KeyE");
  up("KeyE");
  fireEvent.click(key("锁定按住"));
  fireEvent.pointerDown(key("A"), { pointerId: 1, button: 0 });
  fireEvent.pointerDown(screen.getByRole("img", { name: /^左摇杆/ }), {
    pointerId: 2, button: 0, clientX: 50, clientY: 0,
  });
  down("KeyO");
  await settle();
  expect(output().buttons).toEqual(["a", "r", "zl"]);
  expect(output().sticks.left).not.toEqual({ x: 0, y: 0 });
}

describe("离开界面时松开未锁定的按键，不断开设备", () => {
  it.each<[string, (ui: ReturnType<typeof render>) => void]>([
    ["窗口失焦", () => fireEvent.blur(window)],
    ["页面离开", () => fireEvent(window, new Event("pagehide"))],
    ["页面隐藏", () => {
      const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
      fireEvent(document, new Event("visibilitychange"));
      hidden.mockRestore();
    }],
    ["组件卸载", (ui) => ui.unmount()],
  ])("%s", async (_name, leave) => {
    const ui = await open();
    await holdEverything();
    leave(ui);
    await settle();
    expect(output().buttons).toEqual(["zl"]);
    expect(output().sticks.left).toEqual({ x: 0, y: 0 });
    expect(client.getState().connection).toBe("connected");
    // 键盘自动重复不能让按键复活。
    down("KeyO", { repeat: true });
    await settle();
    expect(output().buttons).toEqual(["zl"]);
  });

  it("打开键位设置时也松开，且键盘不再控制手柄", async () => {
    await open();
    await holdEverything();
    fireEvent.click(key("键位设置"));
    down("KeyO");
    await settle();
    expect(output().buttons).toEqual(["zl"]);
    expect(key("急停松键并停用")).toBeDefined();
  });
});

describe("指针", () => {
  it.each(["pointerUp", "pointerCancel"] as const)("拖出后 %s 由捕获者接收", async (end) => {
    await open();
    const a = key("A");
    const captures = new Map<number, Element>();
    a.setPointerCapture = (id) => { captures.set(id, a); };
    fireEvent.pointerDown(a, { pointerId: 7, button: 0 });
    await settle();
    expect(captures.get(7)).toBe(a);
    expect(output().buttons).toEqual(["a"]);
    // jsdom 不实现指针捕获，按实际登记的 pointerId 路由按钮外的事件。
    const outside = { pointerId: 7, clientX: -20, clientY: -20 };
    const target = captures.get(outside.pointerId) ?? document.body;
    fireEvent.pointerMove(target, outside);
    fireEvent[end](target, outside);
    await settle();
    expect(output().buttons).toEqual([]);
  });

  it.each(["pointerUp", "pointerCancel", "lostPointerCapture"] as const)("%s 松开按键", async (end) => {
    await open();
    fireEvent.pointerDown(key("A"), { pointerId: 1, button: 0 });
    fireEvent.pointerDown(key("B"), { pointerId: 2, button: 0 });
    await settle();
    expect(output().buttons).toEqual(["a", "b"]);
    fireEvent[end](key("A"), { pointerId: 1 });
    await settle();
    expect(output().buttons).toEqual(["b"]);
  });

  it.each(["pointerCancel", "lostPointerCapture"] as const)("位移区 %s 后终止拖动", async (end) => {
    await open();
    fireEvent.click(key("鼠标"));
    await settle();
    const pad = screen.getByRole("img", { name: /^位移区/ });
    fireEvent.pointerDown(pad, { pointerId: 3, button: 0, clientX: 10, clientY: 20 });
    fireEvent.pointerMove(pad, { pointerId: 3, clientX: 15, clientY: 17 });
    await settle(16);
    const before = output().pointer;
    expect(before).toEqual({ x: 10, y: -6 });
    fireEvent[end](pad, { pointerId: 3 });
    fireEvent.pointerMove(pad, { pointerId: 3, clientX: 50, clientY: 80 });
    await settle(16);
    expect(output().pointer).toEqual(before);
  });

  it("鼠标右键不触发按键", async () => {
    await open();
    fireEvent.pointerDown(key("A"), { pointerId: 1, button: 2 });
    await settle();
    expect(output().buttons).toEqual([]);
  });
});

describe("键盘", () => {
  it.each([["Space", " "], ["Enter", "Enter"]])("焦点键独占自定义 %s", async (code, value) => {
    const settings = { ...DEFAULT_SETTINGS, bindings: { ...DEFAULT_SETTINGS.bindings, a: code } };
    render(<VirtualGamepad session={session} settings={settings} />);
    fireEvent.click(key("连接"));
    await settle();
    const x = key("X");
    act(() => x.focus());
    down(code, { key: value }, x);
    await settle();
    expect(output().buttons).toEqual(["x"]);
    fireEvent.keyUp(x, { code, key: value });
    await settle();
    expect(output().buttons).toEqual([]);
  });

  it("支持多键同时按，斜推摇杆", async () => {
    await open();
    ["KeyW", "KeyD", "KeyE", "ArrowRight"].forEach((code) => down(code));
    await settle();
    expect(output().buttons).toEqual(["a", "zl"]);
    expect(output().sticks.left).toEqual({ x: 0.707, y: 0.707 });
    ["KeyW", "KeyD", "KeyE", "ArrowRight"].forEach(up);
    await settle();
    expect(output()).toMatchObject({ buttons: [], sticks: { left: { x: 0, y: 0 } } });
  });

  it("输入框聚焦或按着 Ctrl 时不触发；进入输入框时松开已按的键", async () => {
    await open();
    const input = screen.getByLabelText("别处的输入框");
    down("KeyE", {}, input);
    down("KeyC", { ctrlKey: true });
    await settle();
    expect(output().buttons).toEqual([]);
    down("KeyE");
    act(() => input.focus());
    await settle();
    expect(output().buttons).toEqual([]);
  });

  it("焦点在屏幕按键上时可用空格按住", async () => {
    await open();
    fireEvent.keyDown(key("X"), { key: " ", code: "Space" });
    await settle();
    expect(output().buttons).toEqual(["x"]);
    fireEvent.blur(key("X"));
    await settle();
    expect(output().buttons).toEqual([]);
  });

  it("Esc 松开全部，包括锁定", async () => {
    await open();
    await holdEverything();
    down("Escape");
    await settle();
    expect(output().buttons).toEqual([]);
  });
});

describe("宿主的画面", () => {
  const drag = (target: Element) => {
    fireEvent.pointerDown(target, { pointerId: 1, button: 0, clientX: 100, clientY: 100 });
    fireEvent.pointerMove(target, { pointerId: 1, clientX: 140, clientY: 90 });
    fireEvent.pointerUp(target, { pointerId: 1 });
  };
  const moved = () => session.getView().input.pointer;

  it("只有鼠标模式下，在画面上拖动才移动指针；画面里的按钮照常使用", async () => {
    const picture = <><p>画面</p><button type="button">停止采集</button></>;
    render(<VirtualGamepad session={session} screen={picture} screenDraggable emphasis="screen" />);
    await act(() => session.connect("gamepad"));
    await settle();
    drag(screen.getByText("画面"));
    expect(moved()).toEqual({ x: 0, y: 0 });

    await act(() => session.setMode("pointer"));
    await settle();
    expect(screen.queryByRole("img", { name: /位移区/ })).toBeNull();
    drag(key("停止采集"));
    expect(moved()).toEqual({ x: 0, y: 0 });
    drag(screen.getByText("画面"));
    const { x, y } = moved();
    expect(x > 0 && y < 0).toBe(true);
    await settle(50);
    expect(output().pointer).toEqual({ x, y });
  });

  it.each([true, false])("拖动途中画面能否拖动发生变化（先为 %s）：立即松开，不跳动，重新按下才继续", async (first) => {
    const release = vi.spyOn(session, "release");
    const ui = (draggable: boolean) => (
      <VirtualGamepad session={session} screen={<p>画面</p>} screenDraggable={draggable} />
    );
    const { rerender } = render(ui(first));
    await act(() => session.connect("pointer"));
    await settle();
    const target = (draggable: boolean) =>
      draggable ? screen.getByText("画面") : screen.getByRole("img", { name: /位移区/ });
    const old = target(first);
    fireEvent.pointerDown(old, { pointerId: 1, button: 0, clientX: 100, clientY: 100 });
    fireEvent.pointerMove(old, { pointerId: 1, clientX: 110, clientY: 100 });
    await settle(50);
    const before = moved();
    expect(before.x).toBeGreaterThan(0);
    release.mockClear();
    rerender(ui(!first));
    expect(release).toHaveBeenCalledWith("pointer:1");
    for (const element of [old, target(!first)]) {
      fireEvent.pointerMove(element, { pointerId: 1, clientX: 900, clientY: 500 });
      fireEvent.pointerUp(element, { pointerId: 1 });
    }
    await settle(50);
    expect(moved()).toEqual(before);
    drag(target(!first));
    expect(moved().x).toBeGreaterThan(before.x);
    expect(moved().x).toBeLessThan(before.x + 200);
  });

  it("画面不能拖动时仍有位移区，提示也对应", async () => {
    const ui = (draggable: boolean) => <VirtualGamepad session={session} screen={<p>画面</p>} screenDraggable={draggable} />;
    const { rerender } = render(ui(false));
    await act(() => session.connect("pointer"));
    await settle();
    drag(screen.getByText("画面"));
    expect(moved()).toEqual({ x: 0, y: 0 });
    expect(screen.queryByText(/在画面上拖动/)).toBeNull();
    expect(screen.getByText(/在这里拖动/)).toBeTruthy();
    rerender(ui(true));
    expect(screen.getByText(/在画面上拖动/)).toBeTruthy();
    expect(screen.queryByText(/在这里拖动/)).toBeNull();
  });
});

describe("锁定", () => {
  it("切页重挂载只清瞬时输入，原锁定不延期", async () => {
    const ui = await open();
    await holdEverything();
    const lock = session.getView().locks[0]!;
    ui.unmount();
    await settle(500);
    render(<VirtualGamepad session={session} />);
    expect(client.getState()).toMatchObject({ connection: "connected", generation: 1 });
    expect(output().buttons).toEqual(["zl"]);
    expect(session.getView().locks).toEqual([lock]);
    await settle(lock.expiresAt - performance.now());
    expect(output().buttons).toEqual([]);
  });

  it("标出锁定的键，再按一次松开，到时自动松开", async () => {
    await open();
    fireEvent.click(key("锁定按住"));
    fireEvent.pointerDown(key("ZL"), { pointerId: 1, button: 0 });
    fireEvent.pointerUp(key("ZL，已锁定"), { pointerId: 1 });
    await settle();
    expect(output().buttons).toEqual(["zl"]);
    expect(within(screen.getByRole("region", { name: "锁定按住" })).getByText("2:00")).toBeDefined();
    fireEvent.pointerDown(key("ZL，已锁定"), { pointerId: 1, button: 0 });
    await settle();
    expect(output().buttons).toEqual([]);

    fireEvent.pointerDown(key("ZL"), { pointerId: 1, button: 0 });
    await settle(2 * 60_000);
    expect(output().buttons).toEqual([]);
    expect(key("ZL")).toBeDefined();
  });
});

describe("状态显示", () => {
  it.each(["busy", "lost"] as const)("%s 只说明本地清空，接受中立后撤下等待句", async (fault) => {
    await open();
    client.faults.submit = fault;
    down("KeyO");
    await settle();
    const text = document.body.textContent;
    expect(text).toContain(fault === "busy" ? "自动施工占用" : "刚才的输入没有得到确认");
    expect(text).toContain("已清除本地输入，正在等待设备确认（仅指控制端接收中立快照）");
    expect(text).not.toContain("已松开");
    expect(text?.match(/已清除本地输入/g)).toHaveLength(1);
    client.faults.submit = "ok";
    await settle(100);
    expect(document.body.textContent).not.toContain("正在等待设备确认");
    if (fault === "busy") expect(document.body.textContent).not.toContain("自动施工正在使用设备");
    expect(screen.getByRole("region", { name: "本地输入" })).toBeDefined();
  });

  it("oppositeDirections 被拒期间只说明本地清空并等待中立确认，接受中立后撤下等待句且不宣告已松开", async () => {
    await open(MOCK_EASYCON);
    vi.spyOn(client, "submit")
      .mockResolvedValueOnce({ status: "rejected", reason: "oppositeDirections" })
      .mockResolvedValue({ status: "accepted" });
    down("KeyO");
    await settle();
    const pendingText = document.body.textContent ?? "";
    expect(pendingText).toContain("这个设备不能同时按住相反的方向");
    expect(pendingText).toContain("已清除本地输入，正在等待设备确认（仅指控制端接收中立快照）");
    expect(pendingText).not.toContain("已松开");
    expect(pendingText.match(/已清除本地输入/g)).toHaveLength(1);
    await settle(100);
    const settledText = document.body.textContent ?? "";
    expect(settledText).toContain("这个设备不能同时按住相反的方向，已清除本地输入和锁定。");
    expect(settledText).not.toContain("正在等待设备确认");
    expect(settledText).not.toContain("已松开");
  });

  it("未连接时急停禁用并写明原因", () => {
    const { container } = render(<VirtualGamepad session={session} />);
    expect((key("急停未连接") as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByText("模拟设备")).toBeDefined();
    expect(container.querySelector(".pl-header")?.hasAttribute("data-host-stop")).toBe(false);
  });

  it("宿主接管急停时隐藏内部急停并为顶栏标注 data-host-stop", () => {
    const { container } = render(<VirtualGamepad session={session} hostStop />);
    expect(container.querySelector(".pl-header")?.hasAttribute("data-host-stop")).toBe(true);
    expect(screen.queryByRole("button", { name: /急停/ })).toBeNull();
  });

  it.each([
    ["firmwareProcessed", "急停：固件已处理松键", /不代表游戏已收到/],
    ["hostWritten", "急停：松键指令已写出，固件没有回应", /不能确定按键已松开/],
    ["unconfirmed", "急停：无法确认是否松键", /请立即断开设备电源/],
  ] as const)("急停结果 %s", async (result, title, next) => {
    await open();
    client.faults.stop = result;
    client.faults.latencyMs = 100;
    fireEvent.click(key("急停松键并停用"));
    expect(screen.getByRole("alert").textContent).toContain("还不能确定按键已松开");
    await settle(100);
    const alert = screen.getByRole("alert");
    expect(within(alert).getByText(title)).toBeDefined();
    expect(within(alert).getByText(next)).toBeDefined();
    expect(alert.textContent).not.toMatch(/已停止|已停机/);
    expect(key("重新连接")).toBeDefined();
  });

  it("断线清除锁定，重新连接后不恢复旧按键", async () => {
    await open();
    await holdEverything();
    act(() => client.dropLink());
    expect(screen.getByText("连接中断：无法确认是否松键")).toBeDefined();
    fireEvent.click(key("连接"));
    await settle(200);
    down("KeyO", { repeat: true });
    fireEvent.pointerMove(screen.getByRole("img", { name: /^左摇杆/ }), { pointerId: 2, clientX: 60 });
    await settle(200);
    expect(output()).toMatchObject({ buttons: [], sticks: { left: { x: 0, y: 0 } } });
  });

  it("断线后会一直按着键的设备，事先提醒，断线时给出更重的警告", async () => {
    await open(MOCK_EASYCON);
    expect(screen.getByText(/断线后会一直按着最后的键/)).toBeTruthy();
    act(() => client.dropLink());
    expect(screen.getByRole("alert").textContent).toMatch(/连接中断：按键很可能还按着.*拔掉开发板的电/);
    cleanup();
    await open(MOCK_EASYCON);
    client.faults.stop = "hostWritten";
    await act(async () => void (await session.emergencyStop()));
    expect(screen.getByRole("alert").textContent).toMatch(/松键指令已写出.*不会自己松键/);
    expect(screen.getByRole("alert").textContent).not.toMatch(/已确认/);
    cleanup();
    await open(MOCK_TWINJOY);
    expect(screen.queryByText(/断线后会一直按着/)).toBeNull();
    act(() => client.dropLink());
    expect(screen.getByRole("alert").textContent).toContain("连接中断：无法确认是否松键");
  });

  it("设备处理操作或卡写期间只说明已清除本地输入并正在尝试松键，不宣告已松开", async () => {
    await open();
    act(() => client.setOperating(true));
    const text = document.body.textContent ?? "";
    expect(text).toContain("已清除本地输入并正在尝试松键");
    expect(text).not.toContain("已松开");
  });

  it.each([
    [MOCK_TWINJOY, "急停：无法确认是否松键", "请立即断开设备电源"],
    [MOCK_EASYCON, "急停：按键很可能还按着", "请立即拔掉开发板的电"],
  ])("连接中急停失败仍在 connecting 时仍显示无法确认告警与断电指引（%#）", async (device, title, advice) => {
    client.setDevice(device);
    client.faults.latencyMs = 500;
    client.faults.stop = "error";
    render(<VirtualGamepad session={session} />);
    fireEvent.click(key("连接"));
    fireEvent.click(key("急停松键并停用"));
    await settle(250);
    const alert = screen.getByRole("alert");
    expect(alert.textContent).toContain(title);
    expect(alert.textContent).toContain(advice);
  });

  it("设备不支持的按键与模式禁用并说明原因", async () => {
    await open(MOCK_EASYCON);
    const c = key("C，不可用");
    expect(c.getAttribute("aria-disabled")).toBe("true");
    expect(c.title).toContain("伊机控模拟的是普通手柄");
    expect((key("鼠标") as HTMLButtonElement).disabled).toBe(true);
    fireEvent.pointerDown(c, { pointerId: 1, button: 0 });
    await settle();
    expect(output().buttons).toEqual([]);
  });
});

describe("键位设置", () => {
  it("冲突时先提示，确认后移走原键位，并可恢复默认", async () => {
    await open();
    fireEvent.click(key("键位设置"));
    fireEvent.click(key("A：→，点击修改"));
    down("KeyQ");
    expect(screen.getByText(/Q 已用于「L」/)).toBeDefined();
    expect(key("L：Q，点击修改")).toBeDefined();
    fireEvent.click(key("改用于「A」"));
    expect(key("A：Q，点击修改")).toBeDefined();
    expect(key("L：未设置，点击修改")).toBeDefined();
    fireEvent.click(key("恢复默认"));
    expect(key("A：→，点击修改")).toBeDefined();
    expect(key("L：Q，点击修改")).toBeDefined();
  });

  it("保留键不能绑定，Esc 取消", async () => {
    await open();
    fireEvent.click(key("键位设置"));
    fireEvent.click(key("A：→，点击修改"));
    down("Tab");
    expect(screen.getByText(/请换一个/)).toBeDefined();
    down("Escape");
    expect(key("A：→，点击修改")).toBeDefined();
  });
});
