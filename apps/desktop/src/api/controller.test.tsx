import { GamepadSession, describeRelease } from "@pokoloom/virtual-gamepad";
import type { StopResult } from "@pokoloom/virtual-gamepad";
import { emit } from "@tauri-apps/api/event";
import { clearMocks } from "@tauri-apps/api/mocks";
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { EASYCON_LOST, EASYCON_READY, FakeBackend, LOST, READY } from "../test/backend";
import { CaptureController } from "./capture";
import { DeviceController } from "./controller";
import { PadController } from "./pad";
import type { DeviceKind, GamepadView } from "./types";

let backend: FakeBackend;
let devices: DeviceController;
let session: GamepadSession;
const open = async (options?: { follow: boolean }) => {
  devices = new DeviceController(options);
  session = new GamepadSession(devices);
  await devices.started;
};

beforeEach(() => {
  vi.stubGlobal("scrollTo", () => {});
  vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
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
  const show = async () => {
    location.hash = "#/gamepad";
    await open();
    render(<App gamepad={session} devices={devices} pad={new PadController()} capture={new CaptureController()} />);
  };
  const click = (name: string | RegExp) => userEvent.click(screen.getByRole("button", { name }));
  const connect = () => screen.getByRole<HTMLButtonElement>("button", { name: "连接" });

  it("默认不选设备；选好类型和端口后才能连接，端口名只出现在选择框里", async () => {
    await show();
    expect(screen.getByLabelText<HTMLSelectElement>("设备类型").value).toBe("");
    expect(connect().disabled).toBe(true);
    await userEvent.selectOptions(screen.getByLabelText("设备类型"), "twinjoy");
    const port = await screen.findByLabelText<HTMLSelectElement>("串口");
    await waitFor(() => expect(port.disabled).toBe(false));
    expect([...port.options].map((option) => option.textContent)).toEqual(["请选择", "COM3", "COM12"]);
    expect(connect().disabled).toBe(true);
    await userEvent.selectOptions(port, "COM12");
    expect(backend.names()).not.toContain("gamepad_connect");
    await userEvent.click(connect());
    expect(backend.sent("gamepad_connect")).toEqual([{ device: "twinjoy", port: "COM12", mode: "gamepad" }]);
    expect(screen.queryByLabelText("串口")).toBeNull();
    expect(within(screen.getByLabelText("设备状态")).getByText("正在连接")).toBeTruthy();
    await backend.ready();
    devices.select(null);
    expect(devices.getDevices().choice).toEqual({ kind: "twinjoy", port: "COM12" });
    expect(await screen.findByText(/左右手柄都已连接/)).toBeTruthy();
    expect(document.body.textContent).not.toContain("COM12");
    expect(JSON.stringify({ ...localStorage })).not.toContain("COM12");
  });

  it("端口拔掉后刷新，不会留着旧选择", async () => {
    await show();
    await userEvent.selectOptions(screen.getByLabelText("设备类型"), "twinjoy");
    const port = await screen.findByLabelText("串口");
    await screen.findByRole("option", { name: "COM3" });
    await userEvent.selectOptions(port, "COM3");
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
  });

  const pick = (kind: DeviceKind) => userEvent.selectOptions(screen.getByLabelText("设备类型"), kind);
  const lost = () => backend.push({ ...EASYCON_LOST, generation: backend.gamepad.generation, release: { ...EASYCON_LOST.release!, generation: backend.gamepad.generation } });

  it("记住设备类型但不记端口，不自动连接；存的内容不认识时忽略", async () => {
    await show();
    await pick("easycon");
    await userEvent.selectOptions(await screen.findByLabelText("串口"), await screen.findByRole("option", { name: "COM3" }));
    cleanup();
    session.dispose();
    await show();
    expect(devices.getDevices().choice).toEqual({ kind: "easycon", port: null });
    expect(connect().disabled).toBe(true);
    expect(backend.names()).not.toContain("gamepad_connect");
    expect(JSON.stringify({ ...localStorage })).not.toContain("COM3");
    for (const saved of ["simulated", "toString", ""]) {
      localStorage.setItem("pokoloom.gamepad.device", saved);
      expect(new DeviceController().getDevices().choice).toBeNull();
    }
  });

  const pointer = () => screen.getByRole<HTMLInputElement>("radio", { name: "键盘和鼠标" });
  it("伊机控：连接前就提醒断线会按住，缺的功能置灰并说明", async () => {
    await show();
    const warning = () => screen.queryByText("断线后会一直按着最后的键。");
    await pick("twinjoy");
    expect(warning()).toBeNull();
    expect(pointer().disabled).toBe(false);
    const check = () => {
      expect(pointer().disabled).toBe(true);
      expect(screen.getAllByRole("button", { name: /：不可用$/ })).toHaveLength(5);
      expect(screen.getByText(/没有这些按键，没有鼠标模式，没有体感/)).toBeTruthy();
    };
    // 串口还没选时也一样。
    for (const kind of ["easycon", "simulatedEasycon"] as const) {
      await pick(kind);
      expect(warning()?.parentElement?.textContent).toMatch(/立即拔掉开发板的电.*只能确认指令已写出/);
      check();
    }
    await backend.push(EASYCON_READY);
    check();
    expect(screen.getByText(/不报告主机状态/)).toBeTruthy();
    expect(screen.queryByText(/还没有连接，按键不会生效/)).toBeNull();
    await userEvent.click(screen.getByText("设备操作"));
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "唤醒主机" }).disabled).toBe(true);
    expect(screen.getByText(/灰色的操作这个设备不支持/)).toBeTruthy();
    expect(screen.getByRole<HTMLButtonElement>("button", { name: /急停/ }).disabled).toBe(false);
  });

  it("换设备类型后没有上一种的能力、提醒和错误；换回来还在", async () => {
    await show();
    await pick("simulatedEasycon");
    await backend.push({ ...EASYCON_READY, device: "simulatedEasycon" });
    await lost();
    await backend.push({ device: "simulatedEasycon", release: { ...backend.gamepad.release!, device: "simulatedEasycon" }, unreleased: [] });
    const alert = () => screen.getByRole("alert").textContent;
    expect(alert()).toMatch(/按键很可能还按着.*立即拔掉开发板的电/);
    expect(screen.getByText(/与设备的连接中断/)).toBeTruthy();
    await pick("simulatedTwinjoy");
    expect(alert()).toBe("");
    expect(document.body.textContent).not.toMatch(/一直按着|连接中断|没有这些按键|拔掉/);
    expect(screen.queryAllByRole("button", { name: /：不可用$/ })).toEqual([]);
    // 换过去的那种没有连上，也不会把上一种的提醒带出来。
    await backend.push({ device: "simulatedTwinjoy", error: "device_no_answer" });
    expect(alert()).toBe("");
    expect(screen.getByText(/没有设备回应/)).toBeTruthy();
    await pick("simulatedEasycon");
    expect(alert()).toMatch(/按键很可能还按着/);
    expect(document.body.textContent).not.toMatch(/没有设备回应/);
  });

  it("没松键的开发板换了设备也一直提醒，说明是哪一种，同一次不说两遍", async () => {
    await show();
    await pick("easycon");
    await backend.push(EASYCON_READY);
    await lost();
    const alert = () => screen.getByRole("alert");
    const count = () => alert().querySelectorAll("p").length;
    expect(count()).toBe(1);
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
    expect(count()).toBe(2);
    // 两块同样的开发板靠端口区分。
    await backend.push({ unreleased: [left, { ...left, port: "COM12" }] });
    expect(alert().textContent).toMatch(/「伊机控」（COM3）.*「伊机控」（COM12）/);
    // 自己重新连上才消去。
    await backend.push({ ...EASYCON_READY, generation: 3 });
    expect(count()).toBe(0);
  });

  it("同类型开发板切端口、原端口拔除、另一端口握手失败、急停 pending 及原板重连，每块未确认真板都有且仅有一条带端口的提醒", async () => {
    await show();
    await pick("easycon");
    const port = await screen.findByLabelText<HTMLSelectElement>("串口");
    await screen.findByRole("option", { name: "COM3" });
    await userEvent.selectOptions(port, "COM3");
    await backend.push(EASYCON_READY);
    await lost();

    const alert = () => screen.getByRole("alert");
    const items = () => [...alert().querySelectorAll("p")].map((p) => p.textContent ?? "");

    // 1. 刚断线（仍选 COM3）：1 条提醒，且明确带 COM3。
    expect(items()).toHaveLength(1);
    expect(items()[0]).toMatch(/伊机控.*COM3.*按键很可能还按着.*拔掉开发板的电/);

    // 2. 同类型切换端口到 COM12：COM3 提醒仍在且仍带端口，不丢失、不重复。
    await userEvent.selectOptions(await screen.findByLabelText("串口"), "COM12");
    expect(items()).toHaveLength(1);
    expect(items()[0]).toMatch(/伊机控.*COM3.*按键很可能还按着.*拔掉开发板的电/);

    // 3. 原端口拔除刷新清空选择（port = null）：COM3 提醒仍在且仍带端口。
    backend.replies.gamepad_ports = () => ["COM12"];
    await userEvent.selectOptions(await screen.findByLabelText("串口"), "COM3");
    await click("刷新串口");
    await waitFor(() => expect(devices.getDevices().choice).toEqual({ kind: "easycon", port: null }));
    expect(items()).toHaveLength(1);
    expect(items()[0]).toMatch(/伊机控.*COM3.*按键很可能还按着.*拔掉开发板的电/);

    // 4. 另一端口 COM12 尝试连接并在握手时失败：连接中与失败后 COM3 提醒都带端口且仅 1 条。
    await userEvent.selectOptions(await screen.findByLabelText("串口"), "COM12");
    await userEvent.click(connect());
    expect(items()).toHaveLength(1);
    expect(items()[0]).toMatch(/之前用的「伊机控」（COM3）.*按键很可能还按着/);
    await backend.push({ connection: "disconnected", device: "easycon", error: "device_no_answer" });
    expect(items()).toHaveLength(1);
    expect(items()[0]).toMatch(/伊机控.*COM3.*按键很可能还按着/);
    expect(screen.getByText(/没有设备回应/)).toBeTruthy();

    // 5. 另一端口连接中急停 pending：主横幅显示等待回应，下方 COM3 带端口提醒不得被吞掉。
    let resolveEnd!: (value: unknown) => void;
    backend.replies.gamepad_ended = () => new Promise((resolve) => (resolveEnd = resolve));
    await userEvent.click(connect());
    const stopping = userEvent.click(screen.getByRole("button", { name: /急停/ }));
    await waitFor(() => expect(resolveEnd).toBeTruthy());
    expect(items()).toHaveLength(2);
    expect(items()[0]).toMatch(/正在等待设备回应/);
    expect(items()[1]).toMatch(/之前用的「伊机控」（COM3）.*按键很可能还按着/);

    // 急停在 COM12 未打开端口返回 null 后：COM3 提醒仍在且带端口。
    await act(async () => resolveEnd(null));
    await stopping;
    await backend.push({
      connection: "stopped",
      release: null,
      unreleased: [{ ...EASYCON_LOST.unreleased[0]!, latest: false }],
    });
    expect(items().filter((text) => text.includes("COM3"))).toHaveLength(1);

    // 6. 重新连接 COM12 后，COM12 也未确认松键：两块各有且仅有 1 条带各自端口的提醒。
    await userEvent.click(screen.getByRole("button", { name: "重新连接" }));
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
    expect(items()).toHaveLength(2);
    expect(items().filter((text) => text.includes("COM3"))).toHaveLength(1);
    expect(items().filter((text) => text.includes("COM12"))).toHaveLength(1);

    // 7. 原板 COM3 重新连上：COM3 提醒消失，仅留 COM12。
    await backend.push({
      ...EASYCON_READY,
      attempt: backend.gamepad.attempt + 1,
      generation: 3,
      unreleased: [{ ...EASYCON_LOST.unreleased[0]!, port: "COM12", latest: false }],
    });
    expect(items()).toHaveLength(1);
    expect(items()[0]).toMatch(/COM12/);
    expect(items()[0]).not.toMatch(/COM3/);
  });

  it("属性：多块未确认真板在任意切换设备、换端口、清空端口与重连序列下，每块始终有且仅有一条带端口的提醒", async () => {
    await show();
    const kinds: DeviceKind[] = ["easycon", "twinjoy", "simulatedEasycon", "simulatedTwinjoy"];
    const ports = ["COM3", "COM12"];
    let seed = 0x4747_1337;
    const pick = (n: number) => {
      seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
      return seed % n;
    };
    type Entry = GamepadView["unreleased"][number];
    let unreleased: Entry[] = [];
    let gen = 0;

    const assertEveryBoardNamedOnce = () => {
      const texts = [...screen.getByRole("alert").querySelectorAll("p")].map((p) => p.textContent ?? "");
      for (const board of unreleased) {
        const name = board.device === "easycon" ? "伊机控" : "TwinJoy";
        const hits = texts.filter((t) => t.includes(name) && t.includes(`（${board.port}）`));
        expect(hits, `${board.device}:${board.port} -> ${JSON.stringify(texts)}`).toHaveLength(1);
      }
    };

    for (let step = 0; step < 30; step++) {
      const op = pick(4);
      if (op === 0) {
        // 切换设备类型或端口。
        const kind = kinds[pick(kinds.length)]!;
        const port = kind === "easycon" || kind === "twinjoy" ? (pick(3) === 0 ? null : ports[pick(ports.length)]!) : null;
        await act(async () => {
          devices.select({ kind, port });
        });
      } else if (op === 1) {
        // 一块真板断线未确认。
        const dev: "easycon" | "twinjoy" = pick(2) === 0 ? "easycon" : "twinjoy";
        const port = ports[pick(ports.length)]!;
        const holds = dev === "easycon";
        gen += 1;
        unreleased = unreleased
          .filter((b) => !(b.device === dev && b.port === port))
          .map((b) => ({ ...b, latest: false }));
        const latest: Entry = { port, device: dev, cause: "linkLost", result: "unconfirmed", holdsOnLinkLoss: holds, latest: true };
        unreleased.push(latest);
        await backend.push({
          connection: "disconnected",
          capabilities: null,
          device: dev,
          generation: gen,
          release: { generation: gen, device: dev, cause: "linkLost", result: "unconfirmed", holdsOnLinkLoss: holds },
          unreleased: [...unreleased],
          error: "link_lost",
        });
      } else if (op === 2 && unreleased.length > 0) {
        // 其中一块原板重新连上。
        const target = unreleased[pick(unreleased.length)]!;
        unreleased = unreleased.filter((b) => b !== target).map((b) => ({ ...b, latest: false }));
        gen += 1;
        await backend.push({
          ...(target.device === "easycon" ? EASYCON_READY : READY),
          attempt: backend.gamepad.attempt + 1,
          generation: gen,
          unreleased: [...unreleased],
        });
      } else {
        // 连接中或另一端口握手失败。
        const dev: "easycon" | "twinjoy" = pick(2) === 0 ? "easycon" : "twinjoy";
        await backend.push({ connection: "connecting", device: dev, capabilities: null, error: null });
        assertEveryBoardNamedOnce();
        await backend.push({ connection: "disconnected", device: dev, capabilities: null, error: "device_no_answer" });
      }
      assertEveryBoardNamedOnce();
    }
  });

  it.each([
    ["twinjoy", "COM3", /急停：无法确认是否松键.*断开设备电源/],
    ["easycon", "COM3", /急停：按键很可能还按着.*拔掉开发板的电/],
  ] as const)("串口打开卡住 >2.5s 急停时，仍在 connecting 也不吞掉无法确认提醒（%s）", async (kind, portName, expected) => {
    await show();
    await pick(kind);
    const port = await screen.findByLabelText<HTMLSelectElement>("串口");
    await screen.findByRole("option", { name: portName });
    await userEvent.selectOptions(port, portName);
    await userEvent.click(connect());
    expect(devices.getState().connection).toBe("connecting");
    // 后端在 2.5s SETTLE 超时后返回 unconfirmed，但串口仍卡在 open() 中，连接状态仍为 connecting。
    backend.replies.gamepad_ended = () => "unconfirmed";
    await userEvent.click(screen.getByRole("button", { name: /急停/ }));
    await waitFor(() => expect(screen.getByRole("alert").textContent).toMatch(expected));
    expect(devices.getState().connection).toBe("connecting");
  });

  it("端口还没打开就急停，不叫人断电", async () => {
    await show();
    await pick("simulatedTwinjoy");
    await backend.push({ connection: "connecting", device: "simulatedTwinjoy" });
    backend.replies.gamepad_ended = () => null;
    await userEvent.click(screen.getByRole("button", { name: /急停/ }));
    await backend.push({ connection: "stopped" });
    await waitFor(() => expect(screen.getByRole("alert").textContent).toMatch(/没有发送过任何按键/));
    expect(screen.getByRole("alert").textContent).not.toMatch(/电|无法确认/);
  });

  it("急停后换设备类型，不留下急停的结果和停用状态", async () => {
    await show();
    await pick("simulatedEasycon");
    await backend.push({ ...EASYCON_READY, device: "simulatedEasycon" });
    await waitFor(() => expect(session.getView().ready).toBe(true));
    backend.replies.gamepad_ended = () => "hostWritten";
    await userEvent.click(screen.getByRole("button", { name: /急停/ }));
    const release = { generation: 1, device: "simulatedEasycon", cause: "emergencyStop", result: "hostWritten", holdsOnLinkLoss: true } as const;
    await backend.push({ connection: "stopped", capabilities: null, release });
    expect(screen.getByRole("alert").textContent).toMatch(/松键指令已写出.*不会自己松键/);
    expect(document.body.textContent).not.toMatch(/已确认松/);
    await pick("simulatedTwinjoy");
    expect(screen.getByRole("alert").textContent).toBe("");
    expect(screen.getByLabelText("设备状态").textContent).toMatch(/未连接（模拟设备）/);
    expect(document.body.textContent).not.toMatch(/急停后已停用/);
    expect(screen.getByRole("button", { name: "连接" })).toBeTruthy();
  });

  it("正在连接时可以取消和急停", async () => {
    await show();
    await pick("simulatedEasycon");
    await userEvent.click(connect());
    expect(within(screen.getByLabelText("设备状态")).getByText(/正在连接/)).toBeTruthy();
    const ends: unknown[] = [];
    backend.replies.gamepad_end = ({ emergency }) => void ends.push(emergency);
    await click("取消");
    await click(/急停/);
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
    await click(/急停/);
    await waitFor(() => expect(screen.getByRole("alert").textContent).toMatch(warning));
    expect(within(screen.getByLabelText("设备状态")).getByText(/正在连接/)).toBeTruthy();
    delete backend.replies.gamepad_end;
    backend.replies.gamepad_ended = () => "unconfirmed";
    await backend.ready({ device: "simulatedTwinjoy" });
    expect(backend.sent("gamepad_end")).toEqual([{ emergency: true }, { emergency: true }]);
    await waitFor(() => expect(screen.getByRole("alert").textContent).toMatch(warning));
    expect(screen.getByLabelText("设备状态").textContent).toMatch(/急停后已停用/);
    // 用户自己重新连上，才恢复。
    await click("重新连接");
    await backend.push({ connection: "disconnected" });
    await backend.ready({ device: "simulatedTwinjoy" });
    await waitFor(() => expect(session.getView().ready).toBe(true));
    expect(screen.getByRole("alert").textContent).toBe("");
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
    await click(/急停/);
    const alert = () => screen.getByRole("alert").textContent;
    await waitFor(() => expect(alert()).toMatch(/急停：/));
    expect(alert()).toMatch(/之前用的「伊机控」（COM3）.*按键很可能还按着/);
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
      if (stopped) await click(/急停/);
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
    const said = [...screen.getByRole("alert").querySelectorAll("p")].map((line) => line.textContent);
    for (const { port, latest, ...release } of unreleased) {
      const { title, next } = describeRelease(release);
      const listed = said.filter((line) => line.includes(`（${port}）`) && line.includes(title + next)).length;
      const above = said.filter((line) => latest && line === title + next).length;
      expect(listed + above, `${port}：${said.join("\n")}`).toBe(1);
    }
  });

  it("换端口后提醒写明端口，且继续连第二块板急停时两块板的结果都看得到", async () => {
    await show();
    await pick("easycon");
    const port = await screen.findByLabelText<HTMLSelectElement>("串口");
    await screen.findByRole("option", { name: "COM3" });
    await userEvent.selectOptions(port, "COM3");
    await backend.push(EASYCON_READY);

    // 1. 第一块板（COM3）急停未确认；切到 COM12 后，提醒仍须写明 COM3。
    backend.replies.gamepad_ended = () => "unconfirmed";
    await click(/急停/);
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
    await userEvent.selectOptions(await screen.findByLabelText("串口"), "COM12");
    const lines = () => [...screen.getByRole("alert").querySelectorAll("p")].map((p) => p.textContent ?? "");
    expect(lines()).toHaveLength(1);
    expect(lines()[0]).toMatch(/伊机控.*（COM3）.*按键很可能还按着/);

    // 2. 用 COM12 连接途中再次急停，COM12 返回 hostWritten（比 COM3 的 unconfirmed 轻）：
    //    主横幅保留最坏结果（reported=false），下方 COM3 与 COM12 的结果都必须带端口可见。
    await backend.push({ connection: "connecting", error: null });
    backend.replies.gamepad_ended = () => "hostWritten";
    await click(/急停/);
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

  it("设备忙的时候，不说按键已经松开", async () => {
    await show();
    await pick("simulatedTwinjoy");
    await backend.ready({ device: "simulatedTwinjoy", operating: true });
    expect(screen.getByLabelText("输入设备").textContent).toMatch(/正在处理/);
    expect(document.body.textContent).not.toMatch(/已松开/);
  });

  it("模拟设备始终标注", async () => {
    await show();
    await pick("simulatedTwinjoy");
    expect(screen.queryByLabelText("串口")).toBeNull();
    const bar = within(screen.getByLabelText("设备状态"));
    expect(bar.getByText(/未连接（模拟设备）/)).toBeTruthy();
    await userEvent.click(connect());
    await backend.ready({ device: "simulatedTwinjoy" });
    expect(bar.getByText(/已连接（模拟设备）/)).toBeTruthy();
    expect(within(screen.getByLabelText("输入设备")).getByText("模拟设备")).toBeTruthy();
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
    expect(pointer()).toMatchObject({ checked: true, disabled: false });

    await userEvent.click(screen.getByRole("radio", { name: "键盘" }));
    expect(backend.sent("gamepad_set_mode")).toEqual([{ mode: "gamepad" }]);
    // 以设备为准：换好之前仍显示原来的。
    expect(pointer().checked).toBe(true);
    await backend.push({ operating: true });
    expect(pointer().disabled).toBe(true);
    expect(screen.getByText(/正在处理上一项操作/)).toBeTruthy();
    await backend.push({ operating: false, mode: "gamepad" });
    expect(pointer()).toMatchObject({ checked: false, disabled: false });
    // 在悬浮窗上换的也记住。
    await backend.push({ mode: "pointer" });
    cleanup();
    session.dispose();
    backend = new FakeBackend();
    await show();
    expect(pointer().checked).toBe(true);
    // 上次用的方式，这个设备没有。
    await pick("simulatedEasycon");
    expect(pointer().checked).toBe(false);
    await userEvent.click(connect());
    expect(backend.sent("gamepad_connect")).toMatchObject([{ mode: "gamepad" }]);
  });

  it("连接失败和断线时说明原因与处理办法，不显示错误码", async () => {
    await show();
    await backend.push({ error: "port_unavailable" });
    expect(screen.getByText(/打不开这个串口.*关闭占用的程序/)).toBeTruthy();
    await backend.push(LOST);
    expect(screen.getByRole("alert").textContent).toContain("连接中断：无法确认是否松键");
    expect(screen.getByText(/与设备的连接中断。检查连接线/)).toBeTruthy();
    expect(document.body.textContent).not.toMatch(/link_lost|port_unavailable/);
  });

  it("自动施工占用时说明，手柄停用，急停仍可用", async () => {
    await show();
    await backend.ready({ occupied: true });
    expect(within(screen.getByLabelText("设备状态")).getByText("自动施工占用中")).toBeTruthy();
    expect(screen.getByText(/自动施工正在使用设备/)).toBeTruthy();
    expect(session.getView().ready).toBe(false);
    expect(screen.getByRole<HTMLButtonElement>("button", { name: /急停/ }).disabled).toBe(false);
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
    expect(backend.sent("gamepad_host")).toEqual([]);
    await userEvent.click(within(ask).getByRole("button", { name: "返回" }));
    expect(backend.sent("gamepad_host")).toEqual([]);
    await click("唤醒主机");
    await userEvent.click(
      within(screen.getByRole("group", { name: "确认唤醒主机" })).getByRole("button", { name: "唤醒主机" }),
    );
    expect(backend.sent("gamepad_host")).toEqual([{ action: "wake" }]);
    expect(await screen.findByText(/主机已经连接，不需要唤醒/)).toBeTruthy();
  });

  it("切页不断开设备，也不影响悬浮窗", async () => {
    await show();
    await backend.ready();
    await backend.pushPad({ open: true, grab: "keys" });
    location.hash = "#/home";
    await screen.findByRole("heading", { level: 1, name: "首页" });
    location.hash = "#/gamepad";
    await screen.findByRole("heading", { level: 1, name: "虚拟手柄" });
    expect(backend.names()).toEqual([]);
    expect(session.getView().ready).toBe(true);
  });
});
