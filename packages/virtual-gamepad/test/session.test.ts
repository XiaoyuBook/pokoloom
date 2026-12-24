import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { StopResult } from "../src/client.ts";
import { describeStop } from "../src/labels.ts";
import { MOCK_EASYCON, MOCK_TWINJOY, MockControllerClient, type MockFaults } from "../src/mock-client.ts";
import { GamepadSession, STOP_TIMEOUT_MS } from "../src/session.ts";
import { fc } from "./replay.ts";

const wait = (ms: number) => vi.advanceTimersByTimeAsync(ms);

async function connected(client = new MockControllerClient()) {
  const session = new GamepadSession(client);
  await session.connect("gamepad");
  expect(session.getView().ready).toBe(true);
  return { client, session };
}

beforeEach(() => void vi.useFakeTimers());
afterEach(() => void vi.useRealTimers());

describe("连接和模式", () => {
  it("重新连接时先断开，成功后代数递增", async () => {
    const { client, session } = await connected();
    const order: string[] = [];
    for (const name of ["disconnect", "connect"] as const) {
      const real = client[name].bind(client);
      vi.spyOn(client, name).mockImplementation((mode) => (order.push(name), real(mode as "gamepad")));
    }
    await session.connect("pointer");
    expect(order).toEqual(["disconnect", "connect"]);
    expect(session.getView().controller).toMatchObject({ mode: "pointer", generation: 2 });
  });

  it("切换模式期间不能操作，完成后可以", async () => {
    const { client, session } = await connected();
    client.faults.latencyMs = 100;
    const switching = session.setMode("pointer");
    expect(session.getView().ready).toBe(false);
    await wait(100);
    await switching;
    expect(session.getView()).toMatchObject({ ready: true, failed: false, controller: { generation: 1, mode: "pointer" } });
  });

  it("切换失败时说明没有完成，下次操作时清除", async () => {
    const { client, session } = await connected();
    client.faults.setMode = "error";
    await session.setMode("pointer");
    expect(session.getView()).toMatchObject({ failed: true, controller: { mode: "gamepad" } });
    client.faults.setMode = "ok";
    await session.setMode("pointer");
    expect(session.getView()).toMatchObject({ failed: false, controller: { mode: "pointer" } });
  });

  it("自动施工占用时不能操作", async () => {
    const { client, session } = await connected();
    client.set({ occupied: true });
    expect(session.getView().ready).toBe(false);
    await session.setMode("pointer");
    expect(client.getState().mode).toBe("gamepad");
  });

  it("按键变化不会惊动只关心连接的界面", async () => {
    const { client, session } = await connected();
    const [states, inputs] = [vi.fn(), vi.fn()];
    session.subscribe(states);
    session.subscribeHeld(inputs);
    const before = session.getView();
    client.hold({ buttons: ["a"] });
    expect(session.getHeld()).toMatchObject({ buttons: ["a"] });
    expect(session.getView()).toBe(before);
    expect([states.mock.calls.length, inputs.mock.calls.length]).toEqual([0, 1]);
  });
});

describe("急停", () => {
  it.each<[MockFaults["stop"], StopResult]>([
    ["firmwareProcessed", "firmwareProcessed"],
    ["hostWritten", "hostWritten"],
    ["unconfirmed", "unconfirmed"],
    ["error", "unconfirmed"],
    ["hang", "unconfirmed"],
  ])("后端 %s 时如实显示 %s", async (injected, shown) => {
    const { client, session } = await connected();
    client.faults.stop = injected;
    const result = session.emergencyStop();
    expect(session.getView()).toMatchObject({ ready: false, stop: { phase: "pending" } });
    await wait(STOP_TIMEOUT_MS);
    expect(await result).toBe(shown);
    expect(session.getView().stop).toEqual({ phase: "done", cause: "emergencyStop", result: shown });
    // 不论结果如何，须重新连接才能再次操作。
    expect(session.getView().ready).toBe(false);
    await session.connect("gamepad");
    expect(session.getView()).toMatchObject({ ready: true, stop: null });
  });

  it.each([
    [MOCK_EASYCON, true],
    [MOCK_TWINJOY, false],
  ])("超过时限没有结果时，按设备断线后会不会松键给出警告（%#）", async (device, holds) => {
    const { client, session } = await connected(new MockControllerClient(device));
    client.faults.stop = "hang";
    void session.emergencyStop();
    await wait(STOP_TIMEOUT_MS);
    const report = describeStop(session.getView())!;
    expect(report.result).toBe("unconfirmed");
    expect(/不会自己松键.*拔掉开发板的电/.test(report.next)).toBe(holds);
  });

  it("等待结果时重复按下不会再发一次", async () => {
    const { client, session } = await connected();
    const spy = vi.spyOn(client, "emergencyStop");
    expect(session.emergencyStop()).toBe(session.emergencyStop());
    expect(spy).toHaveBeenCalledTimes(1);
  });

  it.each(["emergencyStop", "disconnect"] as const)("重新连接等待断开时按了 %s，之后不再连上", async (end) => {
    const { client, session } = await connected();
    client.faults.stop = "unconfirmed";
    const { disconnect } = client;
    let proceed!: () => void;
    client.disconnect = () => new Promise((resolve) => (proceed = resolve));
    const again = session.connect("gamepad");
    client.disconnect = disconnect;
    await session[end]();
    proceed();
    await again;
    expect(client.getState()).toMatchObject({ generation: 1, connection: end === "disconnect" ? "disconnected" : "stopped" });
    // 之后仍能正常连接。
    await session.connect("gamepad");
    expect(client.getState()).toMatchObject({ generation: 2, connection: "connected" });
  });

  it("断线时按无法确认处理", async () => {
    const { client, session } = await connected();
    client.dropLink();
    expect(session.getView().stop).toEqual({ phase: "done", cause: "linkLost", result: "unconfirmed" });
  });

  it("换了设备之后，上一台的急停结果不再显示", async () => {
    const { client, session } = await connected();
    await session.emergencyStop();
    client.setDevice(MOCK_TWINJOY);
    expect(session.getView().stop).not.toBeNull();
    client.setDevice(MOCK_EASYCON);
    expect(session.getView().stop).toBeNull();
  });
});

const faults = fc.record<MockFaults>({
  latencyMs: fc.constantFrom(0, 30, 1200, 5000),
  stop: fc.constantFrom("firmwareProcessed", "unconfirmed", "error", "hang"),
  connect: fc.constantFrom("ok", "ok", "fail"),
  setMode: fc.constantFrom("ok", "error"),
});
const op = fc.oneof(
  fc.constantFrom("connect", "connect", "stop", "disconnect", "drop", "mode"),
  fc.record({ wait: fc.constantFrom(0, 15, 40, 700, 4000) }),
  fc.record({ faults }),
);

it("属性：急停之后，不重新连接就不能操作；请求期间一直显示在等结果，到时限一定有说法", async () => {
  await fc.assert(
    fc.asyncProperty(fc.array(op, { maxLength: 30 }), async (ops) => {
      const { client, session } = await connected();
      let stoppedIn = 0;
      let deadline = 0;
      for (const one of ops) {
        const { generation } = client.getState();
        if (typeof one === "object") {
          if ("wait" in one) await wait(one.wait);
          else Object.assign(client.faults, one.faults);
        } else if (one === "connect") void session.connect("gamepad");
        else if (one === "disconnect") void session.disconnect();
        else if (one === "drop") client.dropLink();
        else if (one === "mode") void session.setMode("pointer");
        else {
          if (session.getView().stop?.phase !== "pending") deadline = performance.now() + STOP_TIMEOUT_MS;
          stoppedIn = generation;
          void session.emergencyStop();
          expect(session.getView().stop).toEqual({ phase: "pending" });
        }
        const { ready, stop, controller } = session.getView();
        if (controller.generation === stoppedIn) expect(ready).toBe(false);
        if (stop?.phase === "pending") expect(performance.now()).toBeLessThan(deadline);
        // 说能操作时，设备必须真的连着、空闲。
        if (ready) expect(client.getState()).toMatchObject({ connection: "connected", operating: false });
      }
      session.dispose();
    }),
  );
});
