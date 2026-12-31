import { GamepadSession, describeRelease } from "@pokoloom/virtual-gamepad";
import type { StopResult } from "@pokoloom/virtual-gamepad";
import { emit } from "@tauri-apps/api/event";
import { clearMocks } from "@tauri-apps/api/mocks";
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { EASYCON_LOST, EASYCON_READY, FakeBackend, LOST, READY } from "../test/backend";
import { closeLetter, lead, letter, openLetter, openSheet, swap, ticket } from "../test/desktop";
import { CaptureController } from "./capture";
import { DEVICES, DeviceController } from "./controller";
import { PadController } from "./pad";
import type { DeviceKind, GamepadView, HostLink } from "./types";

let backend: FakeBackend;
let devices: DeviceController;
let session: GamepadSession;
const open = async (options?: { follow: boolean }) => {
  devices = new DeviceController(options);
  session = new GamepadSession(devices);
  await devices.started;
};

beforeEach(() => {
  vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
  // jsdom 没有 WebGL，岛上的编辑器只说明画不出来。
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  localStorage.clear();
  backend = new FakeBackend();
});
afterEach(() => {
  cleanup();
  session.dispose();
  clearMocks();
  vi.unstubAllGlobals();
});

describe("手柄通道", () => {
  it("启动时只订阅和取状态，不列端口，更不连接", async () => {
    await open();
    expect(backend.names()).toEqual([]);
    expect(session.getView()).toMatchObject({ ready: false, controller: { connection: "disconnected", device: null } });
  });

  it("后端没有响应时说明，不会一直等", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    backend.replies.gamepad_state = () => {
      throw "crashed";
    };
    await open();
    expect(devices.getState().error).toMatch(/重新启动 PokoLoom/);
  });

  it("取状态期间收到的推送不会被较旧的快照盖掉", async () => {
    let answer!: (value: unknown) => void;
    const old = backend.gamepad;
    backend.replies.gamepad_state = () => new Promise((resolve) => (answer = resolve));
    devices = new DeviceController();
    session = new GamepadSession(devices);
    await waitFor(() => expect(answer).toBeTruthy());
    await backend.push({ error: "link_lost" });
    await act(async () => answer(old));
    expect(devices.getState().error).toMatch(/连接中断/);
  });

  /** 推送、命令的回复和取状态各走各的，到达的先后没有保证。 */
  it("状态不论以什么顺序到达，最后显示的都是最新的", async () => {
    const errors = ["link_lost", "device_timeout", "port_unavailable", null];
    const pushes = errors.map((error, index): GamepadView => ({ ...backend.gamepad, version: 10 + index, error }));
    for (const order of permutations(pushes)) {
      await open();
      for (const view of order) await emit("gamepad", view);
      expect(devices.getState().error, order.map((view) => view.version).join()).toBeNull();
    }
  });

  it("按着的键换算成 -1 到 1，只通知显示按键的地方", async () => {
    await open();
    await backend.ready();
    let changes = 0;
    let presses = 0;
    devices.subscribe(() => changes++);
    devices.subscribeHeld(() => presses++);
    const before = devices.getState();
    await backend.push({
      held: { buttons: ["a", "zl"], left: { x: -1000, y: 0 }, right: { x: 600, y: 800 }, pointerAsleep: true },
    });
    expect(devices.getHeld()).toEqual({
      buttons: ["a", "zl"],
      sticks: { left: { x: -1, y: 0 }, right: { x: 0.6, y: 0.8 } },
      pointerAsleep: true,
    });
    expect([changes, presses]).toEqual([0, 1]);
    expect(devices.getState()).toBe(before);
    // 断开时按键和状态一起变。
    await backend.push(LOST);
    expect(devices.getHeld()).toBeNull();
    expect([changes, presses]).toEqual([1, 2]);
  });

  it("设备报告的限制原样交给手柄界面", async () => {
    await open();
    const limits = { holdsOnLinkLoss: true, unsupportedReason: "没有这些按键" };
    await backend.ready({ capabilities: { ...READY.capabilities!, buttons: ["a"], ...limits } });
    expect(devices.getState().device?.capabilities).toMatchObject({ buttons: ["a"], ...limits });
    await backend.ready();
    expect(devices.getState().device?.capabilities).not.toHaveProperty("unsupportedReason");
  });

  it("急停先发出再取结果，后端没有响应时算无法确认", async () => {
    await open();
    await backend.ready();
    expect(await session.emergencyStop()).toBe("firmwareProcessed");
    expect(backend.calls).toEqual([["gamepad_end", { emergency: true }], ["gamepad_ended", {}]]);
    backend.replies.gamepad_end = () => {
      throw "crashed";
    };
    expect(await session.emergencyStop()).toBe("unconfirmed");
  });

  /** 悬浮窗开着时，用户可能在主窗口换选了别的设备。 */
  it("悬浮窗只跟着连过的设备走，不受主窗口的选择影响，断线警告不会消失", async () => {
    localStorage.setItem("pokoloom.gamepad.device", "simulatedTwinjoy");
    await open({ follow: true });
    await backend.push(EASYCON_READY);
    expect(devices.getState().device?.name).toBe("伊机控");
    await backend.push(EASYCON_LOST);
    expect(session.getView().stop).toMatchObject({ cause: "linkLost", result: "unconfirmed", holdsOnLinkLoss: true });
    expect(devices.getState().device).toMatchObject({ name: "伊机控", capabilities: { modes: ["gamepad"] } });
  });
});

function permutations<T>(items: readonly T[]): T[][] {
  if (items.length < 2) return [[...items]];
  return items.flatMap((item, index) =>
    permutations([...items.slice(0, index), ...items.slice(index + 1)]).map((rest) => [item, ...rest]),
  );
}

describe("设备界面", () => {
  /** 打开软件，抽出设备信纸。 */
  const show = async () => {
    await open();
    render(<App gamepad={session} devices={devices} pad={new PadController()} capture={new CaptureController()} />);
    await openLetter("device");
  };
  const click = (name: string | RegExp) => userEvent.click(screen.getByRole("button", { name }));
  const group = (name: string) => within(screen.getByRole("group", { name }));
  const texts = (elements: HTMLElement[]) => elements.map((element) => element.textContent);
  const pressed = (name: string) => texts(group(name).queryAllByRole("button", { pressed: true }));

  const kind = (which: DeviceKind) =>
    group("设备类型").getByRole("button", { name: new RegExp(`^${DEVICES[which].name}`) });
  const pick = (which: DeviceKind) => userEvent.click(kind(which));
  const pickPort = async (name: string) => userEvent.click(await group("串口").findByRole("button", { name }));
  const connect = () => within(letter()!).getByRole<HTMLButtonElement>("button", { name: "连接" });
  const modes = () => group("控制方式").getAllByRole<HTMLButtonElement>("button");
  const pointer = () => group("控制方式").getByRole<HTMLButtonElement>("button", { name: "键盘和鼠标" });

  /** 急停之后票签上也写着「急停后已停用」，所以要从头对上。 */
  const stopButton = () => screen.getByRole<HTMLButtonElement>("button", { name: /^急停/ });
  /** 左下角的票签，连同只念给读屏软件的字。 */
  const status = () => screen.getByLabelText("设备状态");
  /** 顶上的字条。编辑器也有自己的警告，不能只按角色找。 */
  const alert = () => document.querySelector<HTMLElement>(".pl-app-slips [role=alert]")!;
  const lines = () => [...alert().querySelectorAll("p")].map((line) => line.textContent ?? "");
  const saved = () => JSON.stringify([{ ...localStorage }, { ...sessionStorage }]);

  it("默认不选设备；选好类型和端口后才能连接，连着哪个端口写在信纸上，不存下来", async () => {
    await show();
    expect(pressed("设备类型")).toEqual([]);
    expect(connect().disabled).toBe(true);
    await pick("twinjoy");
    expect(pressed("设备类型")).toEqual([kind("twinjoy").textContent]);
    await waitFor(() => expect(texts(group("串口").getAllByRole("button"))).toEqual(["COM3", "COM12", "刷新串口"]));
    expect(connect().disabled).toBe(true);
    await pickPort("COM12");
    expect(pressed("串口")).toEqual(["COM12"]);
    expect(backend.names()).not.toContain("gamepad_connect");
    await userEvent.click(connect());
    expect(backend.sent("gamepad_connect")).toEqual([{ device: "twinjoy", port: "COM12", mode: "gamepad" }]);
    expect(screen.queryByRole("group", { name: "串口" })).toBeNull();
    expect(within(status()).getByText("正在连接")).toBeTruthy();
    await backend.ready();
    devices.select(null);
    expect(devices.getDevices().choice).toEqual({ kind: "twinjoy", port: "COM12" });
    expect(await screen.findByText(/左右手柄都已连接/)).toBeTruthy();
    expect(letter()!.textContent).toContain("COM12");
    expect(saved()).not.toContain("COM12");
  });

  it("再点一次已经选好的设备类型，选好的串口还在", async () => {
    await show();
    await pick("twinjoy");
    await pickPort("COM12");
    await pick("twinjoy");
    expect(pressed("串口")).toEqual(["COM12"]);
    expect(connect().disabled).toBe(false);
    // 换成别的类型再换回来，要重新选。
    await pick("easycon");
    await pick("twinjoy");
    await group("串口").findByRole("button", { name: "COM12" });
    expect(pressed("串口")).toEqual([]);
  });

  it("连接之前写明还没有在真机上验证过", async () => {
    await show();
    expect(letter()!.textContent).toContain("还没有在真机上验证过");
  });

  it("打开信纸、选类型和端口都不会自己连接；需要时才列端口，只有一个也由用户来选", async () => {
    backend.replies.gamepad_ports = () => ["COM3"];
    await show();
    await pick("simulatedTwinjoy");
    expect(backend.names(), "没有选要插线的设备").toEqual([]);
    await pick("twinjoy");
    expect(await group("串口").findByRole("button", { name: "COM3" })).toBeTruthy();
    expect(pressed("串口")).toEqual([]);
    expect(connect().disabled).toBe(true);
    await pickPort("COM3");
    await closeLetter();
    await openLetter("device");
    await group("串口").findByRole("button", { name: "COM3" });
    expect(connect().disabled).toBe(false);
    expect(new Set(backend.names())).toEqual(new Set(["gamepad_ports"]));
    expect(session.getView().controller.connection).toBe("disconnected");
  });

  it("换了设备类型，端口要重新选，不会拿上一种的端口去连", async () => {
    await show();
    await pick("twinjoy");
    await pickPort("COM3");
    expect(connect().disabled).toBe(false);
    await pick("easycon");
    await group("串口").findByRole("button", { name: "COM3" });
    expect(pressed("串口")).toEqual([]);
    expect(connect().disabled).toBe(true);
  });

  it("端口拔掉后刷新，不会留着旧选择，插回来也要重新选", async () => {
    await show();
    await pick("twinjoy");
    await pickPort("COM3");
    expect(connect().disabled).toBe(false);
    backend.replies.gamepad_ports = () => [];
    await click("刷新串口");
    expect(await screen.findByText(/没有找到串口/)).toBeTruthy();
    expect(connect().disabled).toBe(true);
    backend.replies.gamepad_ports = () => {
      throw "port_list_failed";
    };
    await click("刷新串口");
    expect(await screen.findByText(/没能列出串口/)).toBeTruthy();
    delete backend.replies.gamepad_ports;
    await click("刷新串口");
    expect(await group("串口").findByRole("button", { name: "COM3" })).toBeTruthy();
    expect(pressed("串口")).toEqual([]);
    expect(connect().disabled).toBe(true);
  });

  const lost = () => backend.push({ ...EASYCON_LOST, generation: backend.gamepad.generation, release: { ...EASYCON_LOST.release!, generation: backend.gamepad.generation } });

  it("记住设备类型但不记端口，不自动连接；存的内容不认识时忽略", async () => {
    await show();
    await pick("easycon");
    await pickPort("COM3");
    expect(devices.getDevices().choice).toEqual({ kind: "easycon", port: "COM3" });
    cleanup();
    session.dispose();
    await show();
    expect(devices.getDevices().choice).toEqual({ kind: "easycon", port: null });
    expect(connect().disabled).toBe(true);
    expect(backend.names()).not.toContain("gamepad_connect");
    expect(saved()).not.toContain("COM3");
    for (const kind of ["simulated", "toString", ""]) {
      localStorage.setItem("pokoloom.gamepad.device", kind);
      expect(new DeviceController().getDevices().choice).toBeNull();
    }
  });

  it("伊机控：连接前后都提醒断线会按住，缺的功能不能用并说明", async () => {
    await show();
    const warning = () => screen.queryByText("断线后会一直按着最后的键。");
    const unplug = () => screen.queryByText("拔线之前先断开，");
    await pick("twinjoy");
    expect(warning()).toBeNull();
    expect(pointer().disabled).toBe(false);
    const check = async () => {
      expect(pointer().disabled).toBe(true);
      expect(screen.getByText(/没有这些按键，没有鼠标模式，没有体感/)).toBeTruthy();
      await openSheet("keys");
      const missing = screen.getAllByRole<HTMLButtonElement>("button", { name: /：不可用$/ });
      expect(missing).toHaveLength(5);
      for (const { disabled, title } of missing) expect([disabled, title]).toEqual([true, expect.stringMatching(/没有这些按键/)]);
      await openLetter("device");
    };
    // 串口还没选时也一样。
    for (const kind of ["easycon", "simulatedEasycon"] as const) {
      await pick(kind);
      expect(warning()?.parentElement?.textContent).toMatch(/立即拔掉开发板的电.*只能确认指令已写出/);
      await check();
    }
    await backend.push(EASYCON_READY);
    await check();
    expect(unplug()?.parentElement?.textContent).toMatch(/一直按下去/);
    expect(screen.getByText(/不报告主机状态/)).toBeTruthy();
    expect(screen.queryByText(/还没有连接，按键不会生效/)).toBeNull();
    await userEvent.click(screen.getByText("设备操作"));
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "唤醒主机" }).disabled).toBe(true);
    expect(screen.getByText(/不能点的操作这个设备不支持/)).toBeTruthy();
    expect(stopButton().disabled).toBe(false);
    // 断线会自己松键的，不用这样提醒。
    await backend.ready();
    expect(unplug()).toBeNull();
  });

  it("换设备类型后没有上一种的能力、提醒和错误；换回来还在", async () => {
    await show();
    await pick("simulatedEasycon");
    await backend.push({ ...EASYCON_READY, device: "simulatedEasycon" });
    await lost();
    await backend.push({ device: "simulatedEasycon", release: { ...backend.gamepad.release!, device: "simulatedEasycon" }, unreleased: [] });
    expect(alert().textContent).toMatch(/按键很可能还按着.*立即拔掉开发板的电/);
    expect(screen.getByText(/与设备的连接中断/)).toBeTruthy();
    await pick("simulatedTwinjoy");
    expect(alert().textContent).toBe("");
    expect(document.body.textContent).not.toMatch(/一直按着|连接中断|没有这些按键|拔掉/);
    await openSheet("keys");
    expect(screen.queryAllByRole("button", { name: /：不可用$/ })).toEqual([]);
    await openLetter("device");
    // 换过去的那种没有连上，也不会把上一种的提醒带出来。
    await backend.push({ device: "simulatedTwinjoy", error: "device_no_answer" });
    expect(alert().textContent).toBe("");
    expect(screen.getByText(/没有设备回应/)).toBeTruthy();
    await pick("simulatedEasycon");
    expect(alert().textContent).toMatch(/按键很可能还按着/);
    expect(document.body.textContent).not.toMatch(/没有设备回应/);
  });

  it("没松键的开发板换了设备也一直提醒，说明是哪一种，同一次不说两遍", async () => {
    await show();
    await pick("easycon");
    await backend.push(EASYCON_READY);
    await lost();
    expect(lines()).toHaveLength(1);
    expect(alert().textContent).not.toMatch(/之前用的/);
    // 换类型、正在连、连上模拟设备，都还在。
    await pick("simulatedTwinjoy");
    const other = /之前用的「伊机控」（COM3）.*按键很可能还按着.*立即拔掉开发板的电/;
    expect(alert().textContent).toMatch(other);
    const left = { ...backend.gamepad.unreleased[0]!, latest: false };
    await backend.push({ connection: "connecting", device: "simulatedTwinjoy" });
    expect(alert().textContent).toMatch(other);
    await backend.push({ ...READY, device: "simulatedTwinjoy", generation: 2, unreleased: [left] });
    expect(alert().textContent).toMatch(other);
    const release = { generation: 2, device: "simulatedTwinjoy", cause: "linkLost", result: "unconfirmed", holdsOnLinkLoss: false } as const;
    await backend.push({ connection: "disconnected", capabilities: null, release });
    expect(lines()).toHaveLength(2);
    // 两块同样的开发板靠端口区分。
    await backend.push({ unreleased: [left, { ...left, port: "COM12" }] });
    expect(alert().textContent).toMatch(/「伊机控」（COM3）.*「伊机控」（COM12）/);
    // 自己重新连上才消去。
    await backend.push({ ...EASYCON_READY, generation: 3 });
    expect(lines()).toEqual([]);
  });

  it("同类型开发板切端口、原端口拔除、另一端口握手失败、急停 pending 及原板重连，每块未确认真板都有且仅有一条带端口的提醒", async () => {
    await show();
    await pick("easycon");
    await pickPort("COM3");
    await backend.push(EASYCON_READY);
    await lost();

    // 1. 刚断线（仍选 COM3）：1 条提醒，且明确带 COM3。
    expect(lines()).toHaveLength(1);
    expect(lines()[0]).toMatch(/伊机控.*COM3.*按键很可能还按着.*拔掉开发板的电/);

    // 2. 同类型切换端口到 COM12：COM3 提醒仍在且仍带端口，不丢失、不重复。
    await pickPort("COM12");
    expect(devices.getDevices().choice).toEqual({ kind: "easycon", port: "COM12" });
    expect(lines()).toHaveLength(1);
    expect(lines()[0]).toMatch(/伊机控.*COM3.*按键很可能还按着.*拔掉开发板的电/);

    // 3. 原端口拔除刷新清空选择（port = null）：COM3 提醒仍在且仍带端口。
    backend.replies.gamepad_ports = () => ["COM12"];
    await pickPort("COM3");
    await click("刷新串口");
    await waitFor(() => expect(devices.getDevices().choice).toEqual({ kind: "easycon", port: null }));
    expect(lines()).toHaveLength(1);
    expect(lines()[0]).toMatch(/伊机控.*COM3.*按键很可能还按着.*拔掉开发板的电/);

    // 4. 另一端口 COM12 尝试连接并在握手时失败：连接中与失败后 COM3 提醒都带端口且仅 1 条。
    await pickPort("COM12");
    await userEvent.click(connect());
    expect(lines()).toHaveLength(1);
    expect(lines()[0]).toMatch(/之前用的「伊机控」（COM3）.*按键很可能还按着/);
    await backend.push({ connection: "disconnected", device: "easycon", error: "device_no_answer" });
    expect(lines()).toHaveLength(1);
    expect(lines()[0]).toMatch(/伊机控.*COM3.*按键很可能还按着/);
    expect(screen.getByText(/没有设备回应/)).toBeTruthy();

    // 5. 另一端口连接中急停 pending：主字条显示等待回应，下方 COM3 带端口提醒不得被吞掉。
    let resolveEnd!: (value: unknown) => void;
    backend.replies.gamepad_ended = () => new Promise((resolve) => (resolveEnd = resolve));
    await userEvent.click(connect());
    const stopping = userEvent.click(stopButton());
    await waitFor(() => expect(resolveEnd).toBeTruthy());
    expect(lines()).toHaveLength(2);
    expect(lines()[0]).toMatch(/正在等待设备回应/);
    expect(lines()[1]).toMatch(/之前用的「伊机控」（COM3）.*按键很可能还按着/);

    // 急停在 COM12 未打开端口返回 null 后：COM3 提醒仍在且带端口。
    await act(async () => resolveEnd(null));
    await stopping;
    await backend.push({
      connection: "stopped",
      release: null,
      unreleased: [{ ...EASYCON_LOST.unreleased[0]!, latest: false }],
    });
    expect(lines().filter((text) => text.includes("COM3"))).toHaveLength(1);

    // 6. 重新连接 COM12 后，COM12 也未确认松键：两块各有且仅有 1 条带各自端口的提醒。
    await click("重新连接");
    await backend.push({
      ...EASYCON_READY,
      attempt: backend.gamepad.attempt,
      generation: 2,
      unreleased: [{ ...EASYCON_LOST.unreleased[0]!, port: "COM3", latest: false }],
    });
    await waitFor(() => expect(session.getView().ready).toBe(true));
    await backend.push({
      connection: "disconnected",
      capabilities: null,
      device: "easycon",
      generation: 2,
      release: { ...EASYCON_LOST.release!, generation: 2 },
      unreleased: [
        { ...EASYCON_LOST.unreleased[0]!, port: "COM3", latest: false },
        { ...EASYCON_LOST.unreleased[0]!, port: "COM12", latest: true },
      ],
    });
    expect(lines()).toHaveLength(2);
    expect(lines().filter((text) => text.includes("COM3"))).toHaveLength(1);
    expect(lines().filter((text) => text.includes("COM12"))).toHaveLength(1);

    // 7. 原板 COM3 重新连上：COM3 提醒消失，仅留 COM12。
    await backend.push({
      ...EASYCON_READY,
      attempt: backend.gamepad.attempt + 1,
      generation: 3,
      unreleased: [{ ...EASYCON_LOST.unreleased[0]!, port: "COM12", latest: false }],
    });
    expect(lines()).toHaveLength(1);
    expect(lines()[0]).toMatch(/COM12/);
    expect(lines()[0]).not.toMatch(/COM3/);
  });

  type Release = GamepadView["unreleased"][number];
  type Board = Pick<Release, "device" | "port">;
  it.each([1, 2, 3])("属性：多块未确认真板在任意切换设备、换端口、断线、急停、重连与重新载入序列下，不论字条收没收起、在看哪里，每块始终有且仅有一条带端口的提醒（种子 %i）", async (start) => {
    await show();
    const boards = (["easycon", "twinjoy"] as const).flatMap((device) => ["COM3", "COM12"].map((port): Board => ({ device, port })));
    let seed = start;
    const roll = (n: number) => {
      seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
      // 低位的周期很短，取高位。
      return Math.floor((seed / 2 ** 32) * n);
    };
    const any = <T,>(items: readonly T[]): T => items[roll(items.length)]!;

    // 以下按 `src-tauri/src/gamepad.rs` 的规则推送：重新连上的那块消去，没有确认松键的记下来。
    const left = (board: Board) => backend.gamepad.unreleased.find((one) => one.device === board.device && one.port === board.port);
    const others = (board: Board) =>
      backend.gamepad.unreleased.filter((one) => one !== left(board)).map((one) => ({ ...one, latest: false }));
    const connecting = ({ device }: Board) => backend.push({ connection: "connecting", device, capabilities: null, error: null });
    const connected = (board: Board) => {
      const ready = board.device === "easycon" ? EASYCON_READY : READY;
      return backend.push({ ...ready, generation: backend.gamepad.generation + 1, unreleased: others(board) });
    };
    /** 端口打开过。只是还在握手时，代数仍是上一次的。 */
    const ended = ({ device, port }: Board, cause: Release["cause"], result: StopResult) => {
      const release = { device, cause, result, holdsOnLinkLoss: device === "easycon" };
      return backend.push({
        connection: cause === "emergencyStop" ? "stopped" : "disconnected",
        capabilities: null,
        error: cause === "linkLost" ? "link_lost" : null,
        release: { ...release, generation: backend.gamepad.generation },
        unreleased: [...others({ device, port }), ...(result === "firmwareProcessed" ? [] : [{ ...release, port, latest: true }])],
      });
    };
    /** 端口没有打开过，这次什么也没发送。这块板之前没有确认的仍算数。 */
    const cancelled = (board: Board) => {
      const old = left(board);
      return backend.push({
        connection: "stopped",
        release: old ? { generation: backend.gamepad.generation, device: old.device, cause: old.cause, result: old.result, holdsOnLinkLoss: old.holdsOnLinkLoss } : null,
        unreleased: backend.gamepad.unreleased.map((one) => ({ ...one, latest: one === old })),
      });
    };

    const done: string[] = [];
    const check = () => {
      const context = `${done.join("，")}\n${lines().join("\n")}`;
      for (const board of boards) {
        const said = lines().filter((line) => line.includes(`「${DEVICES[board.device].name}」（${board.port}）`));
        const release = left(board);
        expect(said, context).toHaveLength(release ? 1 : 0);
        // 收起之后也要看得出发生了什么。
        if (release) expect(said[0], context).toContain(describeRelease(release).title);
      }
    };
    const steps: Record<string, () => Promise<unknown>> = {
      选设备: () => {
        const kind = any(["easycon", "twinjoy", "simulatedEasycon", "simulatedTwinjoy"] as const);
        const port = DEVICES[kind].needsPort ? any([null, "COM3", "COM12"]) : null;
        return act(async () => devices.select({ kind, port }));
      },
      断开: async () => {
        const board = any(boards);
        await connected(board);
        check();
        await ended(board, any(["linkLost", "disconnect"]), any(["unconfirmed", "hostWritten"]));
      },
      重新连上: () => connected(any(boards)),
      没有连上: async () => {
        await connecting(any(boards));
        check();
        await backend.push({ connection: "disconnected", error: "device_no_answer" });
      },
      急停: async () => {
        const board = any(boards);
        const reached = any(["连上", "握手", "等端口"]);
        await (reached === "连上" ? connected(board) : connecting(board));
        let answer!: (result: StopResult | null) => void;
        backend.replies.gamepad_ended = () => new Promise((resolve) => (answer = resolve));
        await userEvent.click(stopButton());
        check();
        const result = any(["unconfirmed", "hostWritten", "firmwareProcessed"] as const);
        const old = left(board)?.result ?? null;
        // 命令的答复和推送的状态，谁先到都有可能；等得太久时，答复只能是无法确认。
        const timedOut = roll(4) === 0;
        const arriving = [
          () => act(async () => answer(timedOut ? "unconfirmed" : reached === "等端口" ? old : result)),
          () => (reached === "等端口" ? cancelled(board) : ended(board, "emergencyStop", result)),
        ];
        if (roll(2) === 0) arriving.reverse();
        for (const arrive of arriving) {
          await arrive();
          check();
        }
      },
      收起或展开字条: async () => {
        const folds = within(alert()).queryAllByRole("button");
        if (folds.length > 0) await userEvent.click(any(folds));
      },
      开关信纸或互换: () => (roll(2) === 0 ? swap() : letter() ? closeLetter() : openLetter("device")),
      重新载入: () => {
        cleanup();
        session.dispose();
        return show();
      },
    };
    for (let step = 0; step < 40; step++) {
      const name = any(Object.keys(steps));
      done.push(name);
      await steps[name]!();
      check();
    }
  });

  it.each([
    ["twinjoy", "COM3", /急停：无法确认是否松键.*断开设备电源/],
    ["easycon", "COM3", /急停：按键很可能还按着.*拔掉开发板的电/],
  ] as const)("串口打开卡住 >2.5s 急停时，仍在 connecting 也不吞掉无法确认提醒（%s）", async (kind, portName, expected) => {
    await show();
    await pick(kind);
    await pickPort(portName);
    await userEvent.click(connect());
    expect(devices.getState().connection).toBe("connecting");
    // 后端在 2.5s SETTLE 超时后返回 unconfirmed，但串口仍卡在 open() 中，连接状态仍为 connecting。
    backend.replies.gamepad_ended = () => "unconfirmed";
    await userEvent.click(stopButton());
    await waitFor(() => expect(alert().textContent).toMatch(expected));
    expect(devices.getState().connection).toBe("connecting");
  });

  it("端口还没打开就急停，不叫人断电", async () => {
    await show();
    await pick("simulatedTwinjoy");
    await backend.push({ connection: "connecting", device: "simulatedTwinjoy" });
    backend.replies.gamepad_ended = () => null;
    await userEvent.click(stopButton());
    await backend.push({ connection: "stopped" });
    await waitFor(() => expect(alert().textContent).toMatch(/没有发送过任何按键/));
    expect(alert().textContent).not.toMatch(/电|无法确认/);
  });

  it("没有连接时急停不能用，按了也没有反应", async () => {
    await show();
    expect(stopButton().disabled).toBe(true);
    await userEvent.click(stopButton());
    expect(backend.names()).toEqual([]);
    expect(alert().textContent).toBe("");
  });

  it("急停后换设备类型，不留下急停的结果和停用状态", async () => {
    await show();
    await pick("simulatedEasycon");
    await backend.push({ ...EASYCON_READY, device: "simulatedEasycon" });
    await waitFor(() => expect(session.getView().ready).toBe(true));
    backend.replies.gamepad_ended = () => "hostWritten";
    await userEvent.click(stopButton());
    const release = { generation: 1, device: "simulatedEasycon", cause: "emergencyStop", result: "hostWritten", holdsOnLinkLoss: true } as const;
    await backend.push({ connection: "stopped", capabilities: null, release });
    expect(alert().textContent).toMatch(/松键指令已写出.*不会自己松键/);
    expect(document.body.textContent).not.toMatch(/已确认松/);
    expect(status().textContent).toMatch(/模拟伊机控急停后已停用/);
    await pick("simulatedTwinjoy");
    expect(alert().textContent).toBe("");
    expect(pressed("设备类型")).toEqual([kind("simulatedTwinjoy").textContent]);
    expect(ticket("device").textContent).toBe("输入设备未连接");
    expect(document.body.textContent).not.toMatch(/急停后已停用/);
    expect(connect().disabled).toBe(false);
  });

  it("正在连接时可以取消和急停", async () => {
    await show();
    await pick("simulatedEasycon");
    await userEvent.click(connect());
    expect(within(status()).getByText("正在连接")).toBeTruthy();
    const ends: unknown[] = [];
    backend.replies.gamepad_end = ({ emergency }) => void ends.push(emergency);
    await click("取消");
    await userEvent.click(stopButton());
    expect(ends).toEqual([false, true]);
  });

  it("急停没有送到时，连接途中也一直说明；这次连接迟些连上，会再停一次", async () => {
    await show();
    await pick("simulatedTwinjoy");
    await userEvent.click(connect());
    backend.replies.gamepad_end = () => {
      throw "crashed";
    };
    const warning = /无法确认是否松键.*断开设备电源/;
    await userEvent.click(stopButton());
    await waitFor(() => expect(alert().textContent).toMatch(warning));
    expect(within(status()).getByText("正在连接")).toBeTruthy();
    delete backend.replies.gamepad_end;
    backend.replies.gamepad_ended = () => "unconfirmed";
    await backend.ready({ device: "simulatedTwinjoy" });
    expect(backend.sent("gamepad_end")).toEqual([{ emergency: true }, { emergency: true }]);
    await waitFor(() => expect(alert().textContent).toMatch(warning));
    expect(status().textContent).toMatch(/急停后已停用/);
    // 用户自己重新连上，才恢复。
    await click("重新连接");
    await backend.push({ connection: "disconnected" });
    await backend.ready({ device: "simulatedTwinjoy" });
    await waitFor(() => expect(session.getView().ready).toBe(true));
    expect(alert().textContent).toBe("");
  });

  it("连第二块同样的开发板时急停，第一块没松键的提醒还在", async () => {
    await show();
    await pick("easycon");
    await backend.push(EASYCON_READY);
    await lost();
    await backend.push({ connection: "connecting", error: null });
    backend.replies.gamepad_end = () => {
      throw "crashed";
    };
    await userEvent.click(stopButton());
    await waitFor(() => expect(alert().textContent).toMatch(/急停：/));
    expect(alert().textContent).toMatch(/之前用的「伊机控」（COM3）.*按键很可能还按着/);
  });

  /** 第一块没有确认松键，接着连第二块，途中急停。`null`：端口还没打开。 */
  it.each(
    (["emergencyStop", "linkLost"] as const).flatMap((cause) =>
      (["hostWritten", "unconfirmed"] as const).flatMap((first) =>
        (["hostWritten", "unconfirmed", null] as const).map((second) => ({ cause, first, second })),
      ),
    ),
  )("换第二块同样的开发板时急停，两块的结果都看得到，同一次不说两遍：$cause $first，$second", async ({ cause, first, second }) => {
    await show();
    await pick("easycon");
    await backend.push(EASYCON_READY);
    /** 结束连接，后端随后报告。 */
    const end = async (port: string, cause: "emergencyStop" | "linkLost", result: StopResult | null) => {
      const stopped = cause === "emergencyStop";
      backend.replies.gamepad_ended = () => result;
      if (stopped) await userEvent.click(stopButton());
      const release = result && ({ generation: 1, device: "easycon", cause, result, holdsOnLinkLoss: true } as const);
      const others = backend.gamepad.unreleased.map((old) => ({ ...old, latest: false }));
      const unreleased = release ? [...others, { ...release, port, latest: true }] : others;
      await backend.push({ connection: stopped ? "stopped" : "disconnected", capabilities: null, release, unreleased });
    };
    await end("COM3", cause, first);
    await backend.push({ connection: "connecting", error: null });
    await end("COM12", "emergencyStop", second);

    const { unreleased } = backend.gamepad;
    expect(unreleased).toHaveLength(second ? 2 : 1);
    const said = lines();
    for (const { port, latest: _, ...release } of unreleased) {
      const { title, next } = describeRelease(release);
      const listed = said.filter((line) => line.includes(`「伊机控」（${port}）`));
      expect(listed, `${port}：${said.join("\n")}`).toHaveLength(1);
      expect(listed[0]).toContain(title + next);
    }
  });

  it("换端口后提醒写明端口，且继续连第二块板急停时两块板的结果都看得到", async () => {
    await show();
    await pick("easycon");
    await pickPort("COM3");
    await backend.push(EASYCON_READY);

    // 1. 第一块板（COM3）急停未确认；切到 COM12 后，提醒仍须写明 COM3。
    backend.replies.gamepad_ended = () => "unconfirmed";
    await userEvent.click(stopButton());
    const com3Release = {
      generation: 1,
      device: "easycon",
      cause: "emergencyStop",
      result: "unconfirmed",
      holdsOnLinkLoss: true,
    } as const;
    await backend.push({
      connection: "stopped",
      capabilities: null,
      release: com3Release,
      unreleased: [{ ...com3Release, port: "COM3", latest: true }],
    });
    await pickPort("COM12");
    expect(lines()).toHaveLength(1);
    expect(lines()[0]).toMatch(/伊机控.*（COM3）.*按键很可能还按着/);

    // 2. 用 COM12 连接途中再次急停，COM12 返回 hostWritten（比 COM3 的 unconfirmed 轻）：
    //    主字条保留最坏结果（reported=false），下方 COM3 与 COM12 的结果都必须带端口可见。
    await backend.push({ connection: "connecting", error: null });
    backend.replies.gamepad_ended = () => "hostWritten";
    await userEvent.click(stopButton());
    const com12Release = {
      generation: 1,
      device: "easycon",
      cause: "emergencyStop",
      result: "hostWritten",
      holdsOnLinkLoss: true,
    } as const;
    await backend.push({
      connection: "stopped",
      capabilities: null,
      release: com12Release,
      unreleased: [
        { ...com3Release, port: "COM3", latest: false },
        { ...com12Release, port: "COM12", latest: true },
      ],
    });
    const after = lines();
    expect(after.filter((line) => line.includes("伊机控") && line.includes("（COM3）") && line.includes("按键很可能还按着"))).toHaveLength(1);
    expect(after.filter((line) => line.includes("伊机控") && line.includes("（COM12）") && line.includes("松键指令已写出"))).toHaveLength(1);
    expect(after.some((line) => line.includes("（COM12）") && line.includes("按键很可能还按着"))).toBe(false);
  });

  it("字条看过可以收成一行，仍写明哪块板、出了什么事；换了内容就重新展开", async () => {
    await show();
    await pick("easycon");
    await backend.push(EASYCON_READY);
    let answer!: (result: StopResult) => void;
    backend.replies.gamepad_ended = () => new Promise((resolve) => (answer = resolve));
    await userEvent.click(stopButton());
    await click("收起说明");
    expect(lines()).toEqual(["急停：正在等待设备回应"]);
    // 等回应时收起的，有了结果要重新展开。
    const release = { ...EASYCON_LOST.release!, cause: "emergencyStop" } as const;
    await backend.push({ connection: "stopped", capabilities: null, release, unreleased: [{ ...release, port: "COM3", latest: true }] });
    await act(async () => answer("unconfirmed"));
    const { title, next } = describeRelease(release);
    expect(lines()).toEqual([`「伊机控」（COM3）${title}${next}`]);

    await click("收起说明");
    expect(lines()).toEqual([`「伊机控」（COM3）${title}`]);
    expect(stopButton().disabled).toBe(false);
    await click("展开说明");
    expect(lines()).toEqual([`「伊机控」（COM3）${title}${next}`]);
  });

  it("收起一块板的字条，别的板照样写着办法，那块重新连上以后也一样", async () => {
    await show();
    const old = { ...EASYCON_LOST.unreleased[0]!, latest: false };
    await backend.push({ unreleased: [old, { ...old, port: "COM12" }] });
    const advised = () => lines().map((line) => /立即拔掉开发板的电/.test(line));
    expect(advised()).toEqual([true, true]);
    await userEvent.click(within(alert()).getAllByRole("button", { name: "收起说明" })[0]!);
    expect(advised()).toEqual([false, true]);
    await backend.push({ ...EASYCON_READY, unreleased: [{ ...old, port: "COM12" }] });
    expect(advised()).toEqual([true]);
  });

  it.each(["主窗口", "浮窗"])("收起了一块板的结果，再连另一块时在%s急停，新的结果仍要展开", async (where) => {
    await show();
    await pick("easycon");
    await backend.push(EASYCON_READY);
    backend.replies.gamepad_ended = () => "unconfirmed";
    const stop = async (port: string, where: string) => {
      if (where === "主窗口") await userEvent.click(stopButton());
      const release = { ...EASYCON_LOST.release!, cause: "emergencyStop" } as const;
      const others = backend.gamepad.unreleased.map((old) => ({ ...old, latest: false }));
      await backend.push({ connection: "stopped", capabilities: null, release, unreleased: [...others, { ...release, port, latest: true }] });
    };
    await stop("COM3", "主窗口");
    await click("收起说明");
    await backend.push({ connection: "connecting" });
    await stop("COM12", where);
    // 要拔的是哪一块、怎么办，收起第一块时还没有出现过。
    expect(lines().filter((line) => line.includes("（COM12）"))).toEqual([expect.stringMatching(/立即拔掉开发板的电/)]);
  });

  it("两块同样的板先后急停都没松键，字条不把后一块说成前一块", async () => {
    await show();
    await pick("easycon");
    await backend.push(EASYCON_READY);
    backend.replies.gamepad_ended = () => "unconfirmed";
    const stop = async (port: string) => {
      await userEvent.click(stopButton());
      const release = { ...EASYCON_LOST.release!, cause: "emergencyStop" } as const;
      const others = backend.gamepad.unreleased.map((old) => ({ ...old, latest: false }));
      await backend.push({ connection: "stopped", capabilities: null, release, unreleased: [...others, { ...release, port, latest: true }] });
    };
    await stop("COM3");
    expect(lines()).toEqual([expect.stringMatching(/^「伊机控」（COM3）/)]);
    await backend.push({ connection: "connecting" });
    await stop("COM12");
    expect(lines()).toEqual([
      expect.stringMatching(/^「伊机控」（COM12）/),
      expect.stringMatching(/^之前用的「伊机控」（COM3）/),
    ]);
  });

  it("收起了结果再重新连接，途中仍收着；途中在浮窗又停了一次，话一样也重新展开", async () => {
    await show();
    await pick("easycon");
    await backend.push(EASYCON_READY);
    backend.replies.gamepad_ended = () => "unconfirmed";
    await userEvent.click(stopButton());
    const stopped = (generation: number): Partial<GamepadView> => {
      const release = { ...EASYCON_LOST.release!, cause: "emergencyStop", generation } as const;
      return { connection: "stopped", capabilities: null, release, unreleased: [{ ...release, port: "COM3", latest: true }] };
    };
    await backend.push(stopped(1));
    await click("收起说明");
    // 还收着时，标题后面没有办法那几句。
    const first = () => /立即拔掉开发板的电/.test(lines()[0]!);
    expect([first(), lines().length]).toEqual([false, 1]);
    await backend.push({ connection: "connecting", generation: 2 });
    expect(first()).toBe(false);
    await backend.push(stopped(2));
    expect([first(), lines().length]).toEqual([true, 1]);
  });

  it("设备忙的时候，不说按键已经松开", async () => {
    await show();
    await pick("simulatedTwinjoy");
    await backend.ready({ device: "simulatedTwinjoy", operating: true });
    expect(letter()!.textContent).toMatch(/正在处理/);
    expect(document.body.textContent).not.toMatch(/已松开/);
  });

  /** 票签上盖的邮戳，只看得到、不会念出来。 */
  const postmark = () => ticket("device").closest(".pl-app-ticket")!.querySelector(".pl-postmark")?.textContent;
  it.each(["simulatedTwinjoy", "simulatedEasycon"] as const)("模拟设备在信纸、大小票签和读屏文字里始终标明：%s", async (which) => {
    const { name } = DEVICES[which];
    await show();
    await pick(which);
    expect(screen.queryByRole("group", { name: "串口" })).toBeNull();
    // 没有连接时票签上不写设备，选的是哪种只在信纸上。
    expect(pressed("设备类型")).toEqual([expect.stringMatching(`^${name}`)]);
    expect(within(letter()!).getByText("用来熟悉界面，按键不会发到任何主机。")).toBeTruthy();
    expect(ticket("device").textContent).toBe("输入设备未连接");

    /** 票签上看得见的名字。旁边的情况缩小后只念给读屏软件。 */
    const printed = () => ticket("device").querySelector("b")!.textContent;
    const marked = async (label: string) => {
      expect(letter()!.textContent).toContain(name);
      expect(letter()!.textContent).toContain("按键不会发到任何主机");
      expect(ticket("device").textContent).toBe(name + label);
      // 换游戏画面做主角，票签缩小，写不下全名。
      await swap();
      expect(printed()).toBe("模拟");
      expect(ticket("device").textContent).toContain(`${label}（模拟设备）`);
      await swap();
    };
    await userEvent.click(connect());
    await marked("正在连接");
    await backend.push({ ...(which === "simulatedTwinjoy" ? READY : EASYCON_READY), device: which });
    expect(postmark()).toContain("模拟");
    await marked("已连接");
    // 停用以后邮戳没了，仍然看得出是模拟的，结果的字条上也写着。
    backend.replies.gamepad_ended = () => "firmwareProcessed";
    await userEvent.click(stopButton());
    await backend.push({ connection: "stopped", capabilities: null });
    await marked("急停后已停用");
    expect(lines()[0]).toContain("「模拟设备」急停：固件已处理松键");
    // 真的设备不会这样写。
    await backend.ready();
    expect(ticket("device").textContent).toBe("TwinJoy已连接");
    await swap();
    expect(printed()).toBe("设备");
    expect(postmark()).toBe("已连");
    expect(postmark() + letter()!.textContent!).not.toContain("模拟");
  });

  it.each([
    ["simulatedTwinjoy", "点「手柄」试试，按键不会发到任何主机。", "打开虚拟手柄，按键不会发到任何主机"],
    ["twinjoy", "点「手柄」，用键盘操作主机。", "打开虚拟手柄，用键盘操作主机"],
  ] as const)("看游戏时，画面底下和手柄按钮不把模拟设备说成能操作主机：%s", async (device, foot, says) => {
    const live = { version: 1, generation: 1, phase: "live", source: "obsWindow", error: null, unreleased: false };
    backend.replies.capture_state = () => live;
    backend.replies.capture_frame = () => new ArrayBuffer(0);
    await show();
    await backend.ready({ device });
    await swap();
    expect(document.querySelector(".pl-app-foot")!.textContent).toBe(foot);
    expect(screen.getByRole("button", { name: "手柄" }).getAttribute("aria-description")).toBe(says);
    // 浮窗开着时，正是用户以为在操作主机的时候。
    for (const grab of ["keys", "paused"] as const) {
      await backend.pushPad({ open: true, grab });
      const words = document.querySelector(".pl-app-foot p")!.textContent!;
      expect([grab, words.startsWith("模拟设备：")]).toEqual([grab, device === "simulatedTwinjoy"]);
    }
  });

  it("点了连接，按钮换成别的以后，焦点还在信纸里", async () => {
    await show();
    await pick("simulatedTwinjoy");
    connect().focus();
    await userEvent.keyboard("{Enter}");
    await waitFor(() => expect(screen.queryByRole("button", { name: "连接" })).toBeNull());
    await waitFor(() => expect(letter()!.contains(document.activeElement)).toBe(true));
    // 用户自己把焦点移走的，不抢回来。
    act(() => (document.activeElement as HTMLElement).blur());
    await backend.ready({ device: "simulatedTwinjoy" });
    await act(async () => {});
    expect(document.activeElement).toBe(document.body);
  });

  it.each([
    ["没有连接", { connection: "disconnected" }, "连接", "连接"],
    ["正在连接", { connection: "connecting", device: "twinjoy" }, "稍候", "稍候"],
    ["已经连上", READY, "已连接", "已连"],
    ["自动施工占用", { ...READY, occupied: true }, "施工中", "施工"],
    ["急停之后", { connection: "stopped", device: "twinjoy" }, "重连", "重连"],
  ] satisfies [string, Partial<GamepadView>, string, string][])("票签上的圈或邮戳写着眼下的情况，缩小了也一样：%s", async (_, state, big, small) => {
    await show();
    await backend.push(state);
    // 邮戳上的情况写在最后，前面是串口。
    const words = () => ticket("device").parentElement!.querySelector(".pl-app-ticket-mark")!.textContent!.replace(/^串口/, "");
    expect(words()).toBe(big);
    await swap();
    expect(words()).toBe(small);
  });

  it("邮戳上盖的是这一次连上的时刻，不是第一次的", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    try {
      await show();
      // 时刻是画出来的数字，不是文字，只能比较画得一样不一样。
      const drawn = async (time: string) => {
        vi.setSystemTime(new Date(`2026-01-02T${time}:00`));
        await backend.ready();
        const mark = ticket("device").closest(".pl-app-ticket")!.querySelector(".pl-postmark-band")!.innerHTML;
        await backend.push({ connection: "disconnected", capabilities: null });
        return mark;
      };
      const first = await drawn("09:30");
      expect(await drawn("21:45")).not.toBe(first);
      expect(await drawn("09:30")).toBe(first);
    } finally {
      vi.useRealTimers();
    }
  });

  it.each([
    ["正在连接", { connection: "connecting", device: "twinjoy" }],
    ["自动施工占用中", { ...READY, occupied: true }],
    ["急停后已停用", { connection: "stopped", device: "twinjoy" }],
  ] satisfies [string, Partial<GamepadView>][])("信纸封面上写着设备现在的状态：%s", async (words, state) => {
    await show();
    const cover = () => letter()!.querySelector("header")!.textContent;
    expect(cover()).not.toContain(words);
    await backend.push(state);
    expect(cover()).toContain(words);
  });

  it("控制方式：连接前先选好，连接后立即切换，下次沿用", async () => {
    await show();
    await pick("simulatedTwinjoy");
    await userEvent.click(pointer());
    expect(backend.names()).toEqual([]);
    await userEvent.click(connect());
    expect(backend.sent("gamepad_connect")).toMatchObject([{ mode: "pointer" }]);
    // 正在连接时不能换。
    expect(pointer().disabled).toBe(true);
    await backend.ready({ device: "simulatedTwinjoy", mode: "pointer" });
    expect(pressed("控制方式")).toEqual(["键盘和鼠标"]);
    expect(pointer().disabled).toBe(false);

    await click("键盘");
    expect(backend.sent("gamepad_set_mode")).toEqual([{ mode: "gamepad" }]);
    // 以设备为准：换好之前仍显示原来的。
    expect(pressed("控制方式")).toEqual(["键盘和鼠标"]);
    await backend.push({ operating: true });
    expect(pointer().disabled).toBe(true);
    expect(screen.getByText(/正在处理上一项操作/)).toBeTruthy();
    await backend.push({ operating: false, mode: "gamepad" });
    expect(pressed("控制方式")).toEqual(["键盘"]);
    expect(pointer().disabled).toBe(false);
    // 在浮窗上换的也记住。
    await backend.push({ mode: "pointer" });
    cleanup();
    session.dispose();
    backend = new FakeBackend();
    await show();
    expect(pressed("控制方式")).toEqual(["键盘和鼠标"]);
    // 上次用的方式，这个设备没有。
    await pick("simulatedEasycon");
    expect(pressed("控制方式")).toEqual(["键盘"]);
    await userEvent.click(connect());
    expect(backend.sent("gamepad_connect")).toMatchObject([{ mode: "gamepad" }]);
  });

  it.each([
    ["正在连接", { connection: "connecting", device: "twinjoy" }],
    ["自动施工占用", { ...READY, occupied: true }],
    ["正在处理上一项操作", { ...READY, operating: true }],
  ] satisfies [string, Partial<GamepadView>][])("%s时不能换控制方式，过后就能换", async (_, state) => {
    await show();
    await backend.push(state);
    for (const button of modes()) {
      expect(button.disabled, button.textContent!).toBe(true);
      await userEvent.click(button);
    }
    expect(backend.names()).toEqual([]);
    await backend.push(READY);
    expect(modes().map((button) => button.disabled)).toEqual([false, false]);
    await userEvent.click(pointer());
    expect(backend.sent("gamepad_set_mode")).toEqual([{ mode: "pointer" }]);
  });

  it("急停还没有结果时不能重新连接，有了结果才行", async () => {
    await show();
    await pick("simulatedTwinjoy");
    await backend.ready({ device: "simulatedTwinjoy" });
    let answer!: (result: string) => void;
    backend.replies.gamepad_ended = () => new Promise((resolve) => (answer = resolve));
    await userEvent.click(stopButton());
    const again = () => within(letter()!).getByRole<HTMLButtonElement>("button", { name: "重新连接" });
    expect(again().disabled).toBe(true);
    await act(async () => answer("firmwareProcessed"));
    expect(again().disabled).toBe(false);
  });

  it("急停以后换控制方式，重新连接就用新的", async () => {
    await show();
    await pick("simulatedTwinjoy");
    await backend.ready({ device: "simulatedTwinjoy" });
    await userEvent.click(stopButton());
    await userEvent.click(pointer());
    expect(pressed("控制方式")).toEqual(["键盘和鼠标"]);
    await click("重新连接");
    await waitFor(() => expect(backend.sent("gamepad_connect")).toMatchObject([{ mode: "pointer" }]));
  });

  it("在浮窗上换的控制方式，断开以后还是它，再连接也用它", async () => {
    await show();
    await pick("simulatedTwinjoy");
    await backend.ready({ device: "simulatedTwinjoy" });
    await backend.push({ mode: "pointer" });
    await backend.push({ connection: "disconnected", capabilities: null });
    expect(pressed("控制方式")).toEqual(["键盘和鼠标"]);
    await userEvent.click(connect());
    expect(backend.sent("gamepad_connect")).toMatchObject([{ mode: "pointer" }]);
  });

  it("连着时换的控制方式，下次打开软件还是它", async () => {
    await show();
    await backend.ready();
    // 连上时是键盘，后来在浮窗或信纸上换的。
    await backend.push({ mode: "pointer" });
    cleanup();
    session.dispose();
    backend = new FakeBackend();
    await show();
    expect(pressed("控制方式")).toEqual(["键盘和鼠标"]);
  });

  it("还没选设备时也能先选控制方式", async () => {
    await show();
    expect(pressed("设备类型")).toEqual([]);
    await userEvent.click(pointer());
    expect(pressed("控制方式")).toEqual(["键盘和鼠标"]);
  });

  it("换控制方式没有成功时说明，不会按了没有反应", async () => {
    await show();
    await backend.ready();
    backend.replies.gamepad_set_mode = () => Promise.reject("device_busy");
    await userEvent.click(pointer());
    expect(await within(letter()!).findByText("操作没有完成，请再试一次。")).toBeTruthy();
    expect(pressed("控制方式")).toEqual(["键盘"]);
  });

  it("设备报告没有的控制方式不能选，说明原因，有的照样能选", async () => {
    await show();
    for (const only of ["gamepad", "pointer"] as const) {
      const capabilities = { ...READY.capabilities!, modes: [only], unsupportedReason: "这块板没有另一种" };
      await backend.ready({ mode: only, capabilities });
      expect(modes().map((button) => button.disabled)).toEqual([only === "pointer", only === "gamepad"]);
      for (const button of modes()) await userEvent.click(button);
      expect(backend.sent("gamepad_set_mode")).toEqual([]);
      expect(screen.getByText(/不能选的控制方式.*这块板没有另一种/)).toBeTruthy();
    }
  });

  it("连接失败和断线时说明原因与处理办法，不显示错误码", async () => {
    await show();
    await backend.push({ error: "port_unavailable" });
    expect(screen.getByText(/打不开这个串口.*关闭占用的程序/)).toBeTruthy();
    await backend.push(LOST);
    expect(alert().textContent).toContain("连接中断：无法确认是否松键");
    expect(screen.getByText(/与设备的连接中断。检查连接线/)).toBeTruthy();
    expect(document.body.textContent).not.toMatch(/link_lost|port_unavailable/);
  });

  it("自动施工占用时说明，手柄停用，急停仍可用", async () => {
    await show();
    await backend.ready({ occupied: true });
    expect(within(status()).getByText("自动施工占用中")).toBeTruthy();
    expect(screen.getByText(/自动施工正在使用设备/)).toBeTruthy();
    expect(session.getView().ready).toBe(false);
    await userEvent.click(screen.getByText("设备操作"));
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "断开主机" }).disabled).toBe(true);
    expect(stopButton().disabled).toBe(false);
    await userEvent.click(stopButton());
    expect(backend.sent("gamepad_end")).toEqual([{ emergency: true }]);
  });

  it.each([
    ["左右都连上", {}, "左右手柄都已连接"],
    ["都没连上", { leftReady: false, rightReady: false }, "还没有连接，按键不会生效"],
    ["双手柄合用，只连上左边", { rightReady: false }, "只连接了左手柄，右手柄的按键不会生效"],
    ["双手柄合用，只连上右边", { leftReady: false }, "只连接了右手柄，左手柄的按键不会生效"],
    ["不知道握法，只连上左边", { rightReady: false, grip: null }, "只连接了左手柄，右手柄的按键不会生效"],
    ["只用右手柄", { leftReady: false, grip: "right" }, "右手柄已连接"],
    ["正在配对", { pairing: true }, "开发板正在配对，请不要按键"],
    ["正在唤醒", { waking: true }, "正在唤醒"],
    ["断开了主机", { paused: true }, "已断开，在「设备操作」里选「重连主机」恢复"],
  ] satisfies [string, Partial<HostLink>, string][])("主机的情况照实写：%s", async (_, host, words) => {
    await show();
    await backend.ready({ host: { ...READY.host!, ...host } });
    expect(within(letter()!).getByText(/^主机：/).textContent).toBe(`主机：${words}`);
  });

  it("再点一次同一项设备操作，就收回询问", async () => {
    await show();
    await backend.ready();
    await userEvent.click(screen.getByText("设备操作"));
    await click("唤醒主机");
    expect(screen.getByRole("group", { name: "确认唤醒主机" })).toBeTruthy();
    await userEvent.click(screen.getByRole("button", { name: "唤醒主机", pressed: true }));
    expect(screen.queryByRole("group", { name: "确认唤醒主机" })).toBeNull();
  });

  it("影响主机连接的操作先说明后果，确认后才发送", async () => {
    backend.replies.gamepad_host = () => {
      throw "host_online";
    };
    await show();
    await backend.ready();
    await userEvent.click(screen.getByText("设备操作"));
    await click("唤醒主机");
    const ask = screen.getByRole("group", { name: "确认唤醒主机" });
    expect(ask.textContent).toMatch(/会尝试唤醒.*先尝试松开全部按键/);
    expect(backend.sent("gamepad_host")).toEqual([]);
    await userEvent.click(within(ask).getByRole("button", { name: "返回" }));
    expect(backend.sent("gamepad_host")).toEqual([]);
    await click("唤醒主机");
    const confirm = () => group("确认唤醒主机").getByRole<HTMLButtonElement>("button", { name: "唤醒主机" });
    // 问的时候自动施工接手了，就不能再确认。
    await backend.push({ occupied: true });
    expect(confirm().disabled).toBe(true);
    await backend.push({ occupied: false });
    await userEvent.click(confirm());
    expect(backend.sent("gamepad_host")).toEqual([{ action: "wake" }]);
    expect(await screen.findByText(/主机已经连接，不需要唤醒/)).toBeTruthy();
  });

  it("互换主次、开关信纸都不断开设备，也不影响浮窗", async () => {
    await show();
    await backend.ready();
    await backend.pushPad({ open: true, grab: "keys" });
    // 键盘归主机时 F 是按给主机的，不互换，也不惊动浮窗。
    await swap();
    expect(lead()).toBe("island");
    await backend.pushPad({ grab: "paused" });
    await swap();
    expect(lead()).toBe("game");
    for (const id of ["plan", "picture", "device"] as const) await openLetter(id);
    await openSheet("keys");
    await closeLetter();
    expect(letter()).toBeNull();
    await swap();
    expect(lead()).toBe("island");
    expect(backend.names()).toEqual([]);
    expect(session.getView().ready).toBe(true);
  });
});
