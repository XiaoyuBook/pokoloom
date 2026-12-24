import { GamepadSession } from "@pokoloom/virtual-gamepad";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { CaptureController } from "./capture";
import { DeviceController } from "./controller";
// 由 Rust 测试生成，见 src-tauri/tests/gamepad.rs。
import views from "./fixtures/gamepad.json";
import type { DeviceKind, GamepadView } from "./types";

type Submitted = { generation: number; attachment: number; seq: number; buttons: string[] };
type Reply = (args: Record<string, unknown>) => unknown;

const IDLE = views.idle as GamepadView;
const READY = views.ready as GamepadView;
const EASYCON_READY = views.easyconReady as GamepadView;
const EASYCON_LOST = views.easyconLost as GamepadView;

/** 按 Rust 端的约定回应。状态全部取自 Rust 生成的样例，只改要测的字段。 */
class Backend {
  view: GamepadView = { ...IDLE, version: 1 };
  readonly calls: string[] = [];
  readonly submitted: Submitted[] = [];
  readonly replies: Record<string, Reply> = {};
  resume = { seq: 1, lockId: 0, pointer: { x: 0, y: 0 } };
  #attachments = 0;
  #closeEpoch = 0;

  constructor() {
    vi.stubGlobal("isTauri", true);
    mockIPC((command, args) => this.#serve(command, args as Record<string, unknown>), { shouldMockEvents: true });
  }

  set(patch: Partial<GamepadView>): GamepadView {
    this.view = { ...this.view, ...patch, version: this.view.version + 1 };
    return this.view;
  }
  push(patch: Partial<GamepadView>) {
    return act(async () => {
      await emit("gamepad", this.set(patch));
    });
  }
  /** 连上一台设备。 */
  ready(patch: Partial<GamepadView> = {}) {
    const { version: _, attempt: _a, ...ready } = READY;
    const next = {
      attempt: patch.attempt ?? this.view.attempt,
      generation: this.view.generation + 1,
      epoch: this.view.epoch + 1,
    };
    return this.push({ ...ready, ...next, ...patch });
  }

  #serve(command: string, args: Record<string, unknown>): unknown {
    if (command === "capture_state") {
      return { version: 0, generation: 0, phase: "idle", source: null, error: null, unreleased: false };
    }
    if (command === "capture_sources") return [];
    if (
      command !== "gamepad_submit" &&
      command !== "begin_close_session" &&
      command !== "set_unsaved" &&
      !command.startsWith("plugin:event")
    ) {
      this.calls.push(command);
    }
    const reply = this.replies[command];
    if (reply) return reply(args);
    const { view } = this;
    switch (command) {
      case "get_snapshot":
        return { workspace: { catalog: null, blueprint: null }, editor: { catalog: null, blueprint: null } };
      case "begin_close_session":
        return ++this.#closeEpoch;
      case "set_unsaved":
        return undefined;
      case "gamepad_attach": {
        const usable = view.connection === "connected" && !view.operating && !view.occupied;
        const attachment = { id: ++this.#attachments, epoch: view.epoch, ...this.resume };
        return { state: view, attachment: usable ? attachment : null };
      }
      case "gamepad_submit": {
        const snapshot = args.snapshot as Submitted;
        this.submitted.push(snapshot);
        if (snapshot.attachment !== this.#attachments) return { status: "rejected", reason: "detached" };
        return { status: "accepted" };
      }
      case "gamepad_ports":
        return ["COM12", "COM3"];
      case "gamepad_connect":
        return this.set({
          connection: "connecting",
          attempt: view.attempt + 1,
          mode: args.mode as GamepadView["mode"],
          device: args.device as GamepadView["device"],
          error: null,
        });
      case "gamepad_ended":
        return "firmwareProcessed";
      default:
        return undefined;
    }
  }
}

let backend: Backend;
let devices: DeviceController;
let session: GamepadSession;
const open = async () => {
  devices = new DeviceController();
  session = new GamepadSession(devices);
  await waitFor(() => expect(devices.getDevices().view).not.toBeNull());
};

beforeEach(() => {
  vi.stubGlobal("scrollTo", () => {});
  vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
  localStorage.clear();
  backend = new Backend();
});
afterEach(() => {
  cleanup();
  session.dispose();
  clearMocks();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("手柄通道", () => {
  it("启动时只订阅和取状态，不列端口，更不连接", async () => {
    await open();
    expect(backend.calls).toEqual(["gamepad_attach"]);
    expect(session.getView()).toMatchObject({ ready: false, controller: { connection: "disconnected", device: null } });
  });

  it("取状态期间收到的推送不会被较旧的快照盖掉", async () => {
    let answer!: (value: unknown) => void;
    const old = backend.view;
    backend.replies.gamepad_attach = () => new Promise((resolve) => (answer = resolve));
    devices = new DeviceController();
    session = new GamepadSession(devices);
    await waitFor(() => expect(answer).toBeTruthy());
    await backend.push({ error: "link_lost" });
    await act(async () => answer({ state: old, attachment: null }));
    expect(devices.getState().error).toMatch(/连接中断/);
    // 乱序到达的推送同样丢弃。
    await emit("gamepad", { ...old, error: "device_timeout" });
    expect(devices.getState().error).toMatch(/连接中断/);
  });

  it("界面重新载入时，从后端给的续接点继续", async () => {
    backend.view = { ...READY, version: 5, generation: 3, epoch: 8 };
    backend.resume = { seq: 700, lockId: 41, pointer: { x: 5000, y: -9 } };
    await open();
    await waitFor(() => expect(session.getView().ready).toBe(true));
    session.setLockMode(true);
    session.press("pointer:1", "zl");
    expect(backend.submitted.at(-1)).toMatchObject({
      generation: 3,
      attachment: 1,
      seq: 702,
      pointer: { x: 5000, y: -9 },
      locks: [{ id: 42, button: "zl" }],
    });
  });

  it("急停后重连：gamepad_connect 立即返回、新代 connected 后到最终可用；失败或取消则保持禁用", async () => {
    await open();
    devices.select({ kind: "simulatedTwinjoy", port: null });
    await backend.ready({ device: "simulatedTwinjoy" });
    await waitFor(() => expect(session.getView().ready).toBe(true));

    // 急停后重连，先收到 connecting，稍后事件推送新代 connected。
    backend.replies.gamepad_ended = async () => {
      await emit(
        "gamepad",
        backend.set({
          connection: "stopped",
          release: {
            generation: backend.view.generation,
            cause: "emergencyStop",
            result: "firmwareProcessed",
            holdsOnLinkLoss: false,
          },
        }),
      );
      return "firmwareProcessed";
    };
    await session.emergencyStop();
    expect(session.getView()).toMatchObject({ ready: false, stop: { cause: "emergencyStop" } });

    // 第一次重连失败：告警保留，仍不可输入。
    let settled = false;
    const failed = session.connect("gamepad").then(() => {
      settled = true;
    });
    await waitFor(() => expect(devices.getState().connection).toBe("connecting"));
    expect(settled).toBe(false);
    await backend.push({ connection: "disconnected", error: "port_unavailable" });
    await failed;
    expect(session.getView()).toMatchObject({
      ready: false,
      notice: "commandFailed",
      stop: { cause: "emergencyStop", result: "firmwareProcessed" },
    });

    // 第二次重连成功：等到新代 connected 且中立被接受后才解除急停。
    const recovered = session.connect("gamepad");
    await waitFor(() => expect(devices.getState().connection).toBe("connecting"));
    await backend.ready({ device: "simulatedTwinjoy", mode: "gamepad" });
    await recovered;
    await waitFor(() => expect(session.getView()).toMatchObject({ ready: true, stop: null }));
  });

  it("连接成功事件早于 gamepad_connect IPC 返回时也能按 attempt 正常完成", async () => {
    await open();
    devices.select({ kind: "simulatedTwinjoy", port: null });
    let resolveConnect!: (view: GamepadView) => void;
    backend.replies.gamepad_connect = (args) => {
      const started = backend.set({
        connection: "connecting",
        attempt: backend.view.attempt + 1,
        mode: args.mode as GamepadView["mode"],
        device: args.device as GamepadView["device"],
        error: null,
      });
      return new Promise<GamepadView>((resolve) => {
        resolveConnect = () => resolve(started);
      });
    };
    const connecting = session.connect("gamepad");
    await waitFor(() => expect(resolveConnect).toBeTruthy());
    // 事件先于 invoke 返回到达前端。
    await backend.ready({ device: "simulatedTwinjoy", mode: "gamepad" });
    await act(async () => resolveConnect(backend.view));
    await connecting;
    await waitFor(() => expect(session.getView().ready).toBe(true));
  });

  it("急停未送达时，迟到的新代 connected 不能恢复输入或吞掉告警", async () => {
    await open();
    devices.select({ kind: "simulatedTwinjoy", port: null });
    const connecting = session.connect("gamepad");
    await waitFor(() => expect(devices.getState().connection).toBe("connecting"));
    backend.replies.gamepad_end = () => {
      throw "ipc_failed";
    };
    expect(await session.emergencyStop()).toBe("unconfirmed");
    expect(session.getView().stop).toEqual({
      phase: "done",
      cause: "emergencyStop",
      result: "unconfirmed",
    });
    // 后端未收到急停，连接迟到完成并推送新代 connected。
    await backend.ready({ device: "simulatedTwinjoy", mode: "gamepad" });
    await connecting;
    await waitFor(() => expect(devices.getState().connection).toBe("connected"));
    session.press("key", "a");
    expect(session.getView()).toMatchObject({
      ready: false,
      stop: { phase: "done", cause: "emergencyStop", result: "unconfirmed" },
    });
    expect(backend.submitted.every((s) => s.buttons.length === 0)).toBe(true);
  });

  it("设备操作或占用结束后重新接管；被别的界面接走时不抢回来", async () => {
    await open();
    await backend.ready();
    await waitFor(() => expect(session.getView().ready).toBe(true));
    session.press("pointer:1", "a");
    await backend.push({ operating: true });
    expect(session.getView()).toMatchObject({ ready: false, input: { buttons: [] } });
    await backend.push({ operating: false, epoch: backend.view.epoch + 1 });
    await waitFor(() => expect(session.getView().ready).toBe(true));
    expect(backend.submitted.at(-1)).toMatchObject({ attachment: 3, buttons: [] });

    const attaches = () => backend.calls.filter((name) => name === "gamepad_attach").length;
    const before = attaches();
    let submits = 0;
    backend.replies.gamepad_submit = () => {
      submits += 1;
      return { status: "rejected", reason: "detached" };
    };
    session.press("pointer:1", "a");
    await waitFor(() => expect(session.getView().notice).toBe("detached"));
    const sent = submits;
    await backend.push({ locks: [] });
    expect(session.getView().ready).toBe(false);
    expect(attaches()).toBe(before);
    expect(submits).toBe(sent);
  });

  it("状态可用但后端没给凭据时，等下一次变化，不反复请求", async () => {
    await open();
    let asked = 0;
    backend.replies.gamepad_attach = () => {
      // 避免出错时测试一直循环。
      if (++asked > 5) throw "looping";
      return { state: backend.view, attachment: null };
    };
    await backend.ready();
    await backend.push({ locks: [] });
    expect(asked).toBe(1);
    delete backend.replies.gamepad_attach;
    await backend.push({ epoch: backend.view.epoch + 1 });
    await waitFor(() => expect(session.getView().ready).toBe(true));
  });

  it("接管的回复乱序时只用编号最大的凭据", async () => {
    await open();
    const waiting: (() => void)[] = [];
    let id = 0;
    const attach = () => ({ state: backend.view, attachment: { id: ++id, epoch: backend.view.epoch, ...backend.resume } });
    backend.replies.gamepad_attach = () => {
      const reply = attach();
      return new Promise((resolve) => waiting.push(() => resolve(reply)));
    };
    backend.replies.gamepad_submit = ({ snapshot }) =>
      (snapshot as Submitted).attachment === id ? { status: "accepted" } : { status: "rejected", reason: "detached" };
    await backend.ready();
    await backend.push({ epoch: backend.view.epoch + 1 });
    expect(waiting).toHaveLength(2);
    for (const answer of waiting.reverse()) await act(async () => answer());
    await waitFor(() => expect(session.getView().ready).toBe(true));
    expect(devices.getState().attachment?.id).toBe(2);
    session.press("pointer:1", "a");
    await act(async () => {});
    expect(session.getView()).toMatchObject({ notice: null, input: { buttons: ["a"] } });
  });

  it("断线的推送丢失时，提交被拒后补取一次状态", async () => {
    await open();
    await backend.ready();
    await waitFor(() => expect(session.getView().ready).toBe(true));
    const attaches = () => backend.calls.filter((name) => name === "gamepad_attach").length;
    const before = attaches();
    const refuse = () => {
      // 避免出错时测试一直循环。
      if (attaches() > before + 5) throw "looping";
      return { status: "rejected", reason: "notConnected" };
    };
    backend.replies.gamepad_submit = refuse;
    // 后端还没来得及更新状态时也不反复请求。
    session.press("pointer:1", "a");
    await waitFor(() => expect(attaches()).toBe(before + 1));
    session.press("pointer:1", "b");
    await act(async () => {});
    expect(attaches()).toBe(before + 1);

    delete backend.replies.gamepad_submit;
    await backend.ready();
    await waitFor(() => expect(session.getView().ready).toBe(true));
    backend.replies.gamepad_submit = refuse;
    backend.set({ connection: "disconnected", capabilities: null, error: "link_lost" });
    session.press("pointer:1", "a");
    await waitFor(() => expect(devices.getState().connection).toBe("disconnected"));
    expect(devices.getState().error).toMatch(/连接中断/);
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
    const flags: unknown[] = [];
    const before = backend.calls.length;
    backend.replies.gamepad_end = ({ emergency }) => void flags.push(emergency);
    expect(await session.emergencyStop()).toBe("firmwareProcessed");
    expect(backend.calls.slice(before)).toEqual(["gamepad_end", "gamepad_ended"]);
    expect(flags).toEqual([true]);
    backend.replies.gamepad_end = () => {
      throw "crashed";
    };
    expect(await session.emergencyStop()).toBe("unconfirmed");
  });

  /** 与 `src-tauri/tests/gamepad.rs` 共用：Rust 用它核对开发板收到的报文。改动后用 `UPDATE_FIXTURES=1` 重新生成。 */
  it("生成后端测试使用的快照样例", async () => {
    await open();
    vi.useFakeTimers();
    backend.resume = { ...backend.resume, seq: 10 };
    await backend.ready({ mode: "pointer" });
    await act(() => vi.advanceTimersByTimeAsync(0));
    expect(session.getView().ready).toBe(true);
    backend.submitted.length = 0;
    for (const button of READY.capabilities!.buttons) {
      session.press("pointer:1", button);
      session.release("pointer:1");
    }
    session.setLockMode(true);
    session.press("pointer:1", "zl");
    session.startStick("pointer:2", "left", -1, 0);
    session.startStick("pointer:3", "right", 0.6, 0.8);
    session.startPointer("pointer:4");
    session.movePointer("pointer:4", 120, -45);
    await act(() => vi.advanceTimersByTimeAsync(20));
    session.releaseAll();
    const actual = backend.submitted.map((snapshot) => ({ ...snapshot, generation: 0, attachment: 0 }));
    const path = "src/api/fixtures/gamepad-snapshots.json";
    if (process.env.UPDATE_FIXTURES || !existsSync(path)) {
      writeFileSync(path, `[\n${actual.map((snapshot) => `  ${JSON.stringify(snapshot)}`).join(",\n")}\n]\n`);
    }
    expect(actual).toEqual(JSON.parse(readFileSync(path, "utf8")));
  });
});

describe("设备界面", () => {
  const show = async () => {
    location.hash = "#/gamepad";
    await open();
    render(<App gamepad={session} devices={devices} capture={new CaptureController()} />);
  };
  const click = (name: string | RegExp) => userEvent.click(screen.getByRole("button", { name }));
  const connect = () => screen.getByRole<HTMLButtonElement>("button", { name: "连接" });

  it("默认不选设备；选好类型和端口后才能连接，端口名只出现在选择框里", async () => {
    let request: unknown;
    await show();
    expect(screen.getByLabelText<HTMLSelectElement>("设备类型").value).toBe("");
    expect(connect().disabled).toBe(true);
    await userEvent.selectOptions(screen.getByLabelText("设备类型"), "twinjoy");
    const port = await screen.findByLabelText<HTMLSelectElement>("串口");
    await waitFor(() => expect(port.disabled).toBe(false));
    expect([...port.options].map((option) => option.textContent)).toEqual(["请选择", "COM3", "COM12"]);
    expect(connect().disabled).toBe(true);
    await userEvent.selectOptions(port, "COM12");
    expect(backend.calls).not.toContain("gamepad_connect");
    backend.replies.gamepad_connect = (args) => {
      request = args;
      return backend.set({
        connection: "connecting",
        attempt: backend.view.attempt + 1,
        mode: args.mode as GamepadView["mode"],
        device: "twinjoy",
      });
    };
    await userEvent.click(connect());
    expect(request).toEqual({ device: "twinjoy", port: "COM12", mode: "gamepad" });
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
  const lost = () => backend.push({ ...EASYCON_LOST, generation: backend.view.generation, release: { ...EASYCON_LOST.release!, generation: backend.view.generation } });

  it("记住设备类型但不记端口，不自动连接；存的内容不认识时忽略", async () => {
    await show();
    await pick("easycon");
    await userEvent.selectOptions(await screen.findByLabelText("串口"), await screen.findByRole("option", { name: "COM3" }));
    cleanup();
    session.dispose();
    await show();
    expect(devices.getDevices().choice).toEqual({ kind: "easycon", port: null });
    expect(connect().disabled).toBe(true);
    expect(backend.calls).not.toContain("gamepad_connect");
    expect(JSON.stringify({ ...localStorage })).not.toContain("COM3");
    for (const saved of ["simulated", "toString", ""]) {
      localStorage.setItem("pokoloom.gamepad.device", saved);
      expect(new DeviceController().getDevices().choice).toBeNull();
    }
  });

  it("伊机控：连接前就提醒断线会按住，缺的功能置灰并说明", async () => {
    await show();
    const warning = () => screen.queryByText("断线后会一直按着最后的键。");
    await pick("twinjoy");
    expect(warning()).toBeNull();
    await pick("simulatedEasycon");
    expect(warning()?.parentElement?.textContent).toMatch(/立即拔掉开发板的电.*只能确认指令已写出/);
    const check = () => {
      expect(screen.getByRole<HTMLButtonElement>("button", { name: "鼠标" }).disabled).toBe(true);
      expect(screen.getAllByRole("button", { name: /，不可用$/ })).toHaveLength(5);
      expect(screen.getByText(/没有这些按键，没有鼠标模式，没有体感/)).toBeTruthy();
    };
    check();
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
    await backend.push({ device: "simulatedEasycon", release: { ...backend.view.release!, device: "simulatedEasycon" }, unreleased: [] });
    const alert = () => screen.getByRole("alert").textContent;
    expect(alert()).toMatch(/按键很可能还按着.*立即拔掉开发板的电/);
    expect(screen.getByText(/与设备的连接中断/)).toBeTruthy();
    await pick("simulatedTwinjoy");
    expect(alert()).toBe("");
    expect(document.body.textContent).not.toMatch(/一直按着|连接中断|没有这些按键|拔掉/);
    expect(screen.queryAllByRole("button", { name: /，不可用$/ })).toEqual([]);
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
    const left = { ...backend.view.unreleased[0]!, latest: false };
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

  it("模拟设备始终标注", async () => {
    await show();
    await userEvent.selectOptions(screen.getByLabelText("设备类型"), "simulatedTwinjoy");
    expect(screen.queryByLabelText("串口")).toBeNull();
    expect(screen.getByText("模拟设备", { selector: ".pl-tag" })).toBeTruthy();
    await userEvent.click(connect());
    await backend.ready({ device: "simulatedTwinjoy" });
    expect(within(screen.getByLabelText("设备状态")).getByText(/已连接.*模拟设备/)).toBeTruthy();
    expect(screen.getByText("模拟设备", { selector: ".pl-tag" })).toBeTruthy();
  });

  it("连接失败和断线时说明原因与处理办法，不显示错误码", async () => {
    await show();
    await backend.push({ error: "port_unavailable" });
    expect(screen.getByText(/打不开这个串口.*关闭占用的程序/)).toBeTruthy();
    await backend.push(views.lost as GamepadView);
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

  it("设备操作或卡写期间只提示正在尝试松键，不宣告按键已松开", async () => {
    await show();
    await backend.ready({ operating: true });
    const notice = screen.getByText(/已清除本地输入并正在尝试松键/);
    expect(notice).toBeTruthy();
    expect(notice.textContent).not.toContain("已松开");
  });

  it("影响主机连接的操作先说明后果，确认后才发送", async () => {
    let action: unknown;
    backend.replies.gamepad_host = (args) => {
      action = args.action;
      throw "host_online";
    };
    await show();
    await backend.ready();
    await userEvent.click(screen.getByText("设备操作"));
    await click("唤醒主机");
    const ask = screen.getByRole("group", { name: "确认唤醒主机" });
    expect(action).toBeUndefined();
    await userEvent.click(within(ask).getByRole("button", { name: "返回" }));
    expect(action).toBeUndefined();
    await click("唤醒主机");
    await userEvent.click(
      within(screen.getByRole("group", { name: "确认唤醒主机" })).getByRole("button", { name: "唤醒主机" }),
    );
    expect(action).toBe("wake");
    expect(await screen.findByText(/主机已经连接，不需要唤醒/)).toBeTruthy();
  });

  it("页面失焦和切页不断开设备，只松开未锁定的按键", async () => {
    await show();
    await backend.ready();
    await waitFor(() => expect(session.getView().ready).toBe(true));
    fireEvent.keyDown(document.body, { code: "KeyO" });
    expect(session.getView().input.buttons).toHaveLength(1);
    fireEvent.blur(window);
    expect(session.getView().input.buttons).toEqual([]);
    location.hash = "#/home";
    await screen.findByRole("heading", { level: 1, name: "首页" });
    expect(backend.calls).not.toContain("gamepad_end");
    expect(session.getView().ready).toBe(true);
  });
});
