import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ReleaseReport, StopResult } from "../src/client.ts";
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

  it("重新连接还在等断开时会话被销毁，之后不再连上", async () => {
    const { client, session } = await connected();
    client.faults.latencyMs = 100;
    const connect = vi.spyOn(client, "connect");
    const switching = session.connect("pointer");
    session.dispose();
    await wait(1000);
    await switching;
    expect(connect).not.toHaveBeenCalled();
    expect(client.getState().connection).toBe("disconnected");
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
    const reported = injected === shown;
    expect(session.getView().stop).toEqual({ phase: "done", cause: "emergencyStop", result: shown, reported });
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
    expect(session.getView().stop).toEqual({ phase: "done", cause: "linkLost", result: "unconfirmed", reported: true });
  });

  it.each([
    ["连接先完成", 1000, 5000],
    ["急停先完成", 5000, 0],
  ])("急停没有送到，之前发起的连接迟些才连上（%s）：不恢复，告警一直在，并且再停一次", async (_, connecting, stopping) => {
    const client = new MockControllerClient();
    const session = new GamepadSession(client);
    const shown: unknown[] = [];
    client.faults.latencyMs = connecting;
    void session.connect("gamepad");
    session.subscribe(() => {
      const { ready, stop } = session.getView();
      shown.push(ready ? "ready" : stop?.phase === "done" ? stop.result : (stop?.phase ?? "nothing"));
    });
    Object.assign(client.faults, { latencyMs: stopping, stop: "error" });
    void session.emergencyStop();
    await wait(0);
    Object.assign(client.faults, { latencyMs: 0, stop: "firmwareProcessed" });
    if (stopping === 0) {
      expect(session.getView()).toMatchObject({ controller: { connection: "connecting" }, stop: { result: "unconfirmed" } });
    }
    await wait(6000);
    expect(client.getState()).toMatchObject({ connection: "stopped", generation: 1 });
    expect(new Set(shown)).toEqual(new Set(["pending", "unconfirmed"]));
    await session.connect("gamepad");
    expect(session.getView()).toMatchObject({ ready: true, stop: null });
  });

  it.each(["失败", "取消", "再次急停"])("重新连接%s时，仍然停用，告警还在", async (how) => {
    const { client, session } = await connected();
    client.faults.stop = "error";
    await session.emergencyStop();
    client.faults.latencyMs = 100;
    if (how === "失败") client.faults.connect = "fail";
    const again = session.connect("gamepad");
    await wait(60);
    expect(session.getView()).toMatchObject({ controller: { connection: "connecting" }, stop: { result: "unconfirmed" } });
    client.faults.stop = "firmwareProcessed";
    if (how === "取消") void session.disconnect();
    if (how === "再次急停") void session.emergencyStop();
    await wait(1000);
    await again;
    expect(client.getState().connection).toBe(how === "再次急停" ? "stopped" : "disconnected");
    // 后来的回执只说明后来那一次，不能追认之前没有确认的。
    expect(session.getView()).toMatchObject({ ready: false, stop: { cause: "emergencyStop", result: "unconfirmed" } });
  });

  it.each([
    ["没有再点连接", []],
    ["之后又点了连接，但它更晚才送到", [80]],
  ])("连接的请求还在路上时按急停，它连上后也不算重新连接（%s）", async (_, later) => {
    const { client, session } = await connected();
    await session.emergencyStop();
    const { connect } = MockControllerClient.prototype;
    const delays = [50, ...later];
    client.connect = async (mode) => {
      await new Promise((resolve) => setTimeout(resolve, delays.shift()));
      if (client.getState().connection !== "stopped") throw new Error("模拟：设备忙");
      return connect.call(client, mode);
    };
    void session.connect("gamepad");
    await session.emergencyStop();
    const again = vi.spyOn(client, "emergencyStop");
    for (const _ of later) void session.connect("gamepad");
    client.faults.latencyMs = 40;
    await wait(200);
    expect(again).toHaveBeenCalledTimes(1);
    expect(client.getState()).toMatchObject({ connection: "stopped", generation: 2 });
    expect(session.getView().ready).toBe(false);
  });

  it("还在等上一次的结果时又按急停，这期间别的窗口发起的连接也作废", async () => {
    const client = new MockControllerClient();
    const session = new GamepadSession(client);
    client.faults.stop = "error";
    const first = session.emergencyStop();
    void client.connect("gamepad");
    expect(session.emergencyStop()).toBe(first);
    client.faults.stop = "firmwareProcessed";
    await wait(10);
    expect(client.getState()).toMatchObject({ connection: "stopped", generation: 1 });
    expect(session.getView()).toMatchObject({ ready: false, stop: { result: "unconfirmed" } });
  });

  /** 推送和命令的回复各走各的，「已断开」可能被更新的「正在连接」盖掉。 */
  it("没看到断开就重新连上了，也恢复", async () => {
    const { client, session } = await connected();
    client.faults.stop = "error";
    await session.emergencyStop();
    client.disconnect = async () => {};
    await session.connect("gamepad");
    expect(client.getState()).toMatchObject({ connection: "connected", generation: 2 });
    expect(session.getView()).toMatchObject({ ready: true, stop: null });
  });

  it.each(["急停的答复", "后端的报告"])("%s先到时，都以后端的报告为准", async (first) => {
    const { client, session } = await connected();
    const release = { generation: 1, cause: "emergencyStop", result: "hostWritten" } as const;
    let answer!: (result: StopResult) => void;
    client.emergencyStop = () => new Promise((resolve) => (answer = resolve));
    const stop = session.emergencyStop();
    const steps = [
      async () => (answer("hostWritten"), await stop),
      async () => client.set({ connection: "stopped", release }),
    ];
    for (const step of first === "急停的答复" ? steps : steps.toReversed()) await step();
    expect(session.getView().stop).toMatchObject({ result: "hostWritten", reported: true });
  });

  it("重新连接途中又急停，后端有了新的报告：显示的仍是之前更坏的那次，不能算作新的这次", async () => {
    const { client, session } = await connected();
    client.faults.stop = "unconfirmed";
    await session.emergencyStop();
    expect(session.getView().stop).toMatchObject({ result: "unconfirmed", reported: true });
    Object.assign(client.faults, { latencyMs: 100, stop: "hostWritten" });
    void session.connect("gamepad");
    void session.emergencyStop();
    await wait(200);
    expect(client.getState()).toMatchObject({ connection: "stopped", release: { result: "hostWritten" } });
    expect(session.getView().stop).toMatchObject({ result: "unconfirmed", reported: false });
  });

  /** 悬浮窗上也有急停，重新连接却只能在主窗口里做。 */
  it("在另一个窗口里重新连接后，这里也恢复", async () => {
    const { client, session } = await connected();
    await session.emergencyStop();
    client.faults.latencyMs = 100;
    void client.connect("gamepad");
    expect(session.getView()).toMatchObject({ ready: false, stop: { result: "firmwareProcessed" } });
    await wait(100);
    expect(session.getView()).toMatchObject({ ready: true, stop: null });
  });

  it("另一个窗口已经重新连上后，之前那次急停迟到的结果不算在下一次头上", async () => {
    const { client, session } = await connected();
    client.faults.stop = "hang";
    void session.emergencyStop();
    await client.disconnect();
    await client.connect("gamepad");
    // 还在等结果时，界面说正在急停，就不能同时说可以操作。
    expect(session.getView()).toMatchObject({ ready: false, stop: { phase: "pending" } });
    await wait(STOP_TIMEOUT_MS);
    expect(session.getView()).toMatchObject({ ready: true, stop: null });
    client.faults.stop = "firmwareProcessed";
    await session.emergencyStop();
    expect(session.getView().stop).toMatchObject({ result: "firmwareProcessed" });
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

/** 每个动作各有各的延迟和故障，请求才会先发后到。 */
const op = fc.oneof(
  {
    weight: 3,
    arbitrary: fc.record({
      act: fc.constantFrom("connect", "connect", "elsewhere", "stop", "stop", "disconnect", "drop", "mode"),
      faults: fc.record<MockFaults>({
        latencyMs: fc.constantFrom(0, 30, 1200, 5000),
        stop: fc.constantFrom("firmwareProcessed", "unconfirmed", "error", "hang"),
        connect: fc.constantFrom("ok", "ok", "fail"),
        setMode: fc.constantFrom("ok", "error"),
      }),
      settle: fc.boolean(),
    }),
  },
  { weight: 1, arbitrary: fc.record({ wait: fc.constantFrom(15, 40, 700, 4000) }) },
);
const SEVERITY = { firmwareProcessed: 1, hostWritten: 2, unconfirmed: 3 };
const LIVE = ["connecting", "connected"];
/** 一次松键结果里告诉用户的内容。 */
const told = ({ cause, result, holdsOnLinkLoss }: Omit<ReleaseReport, "generation" | "result"> & { result: StopResult | null }) => ({
  cause,
  result,
  holdsOnLinkLoss,
});

it("属性：急停之后，只有后来发起的连接连上才能操作，之前一直看得到最坏的结果；到时限一定有说法，总能恢复", async () => {
  await fc.assert(
    fc.asyncProperty(fc.array(op, { maxLength: 30 }), fc.boolean(), async (ops, own) => {
      const client = new MockControllerClient();
      const session = new GamepadSession(client);
      // 用户的急停和连接请求按先后编号。
      let count = 0;
      let stoppedAt = 0;
      let requestedAt = 0;
      // 急停之后还没有重新连上，以及这期间最坏的结果。
      let owed = false;
      let worst = 0;
      let deadline = 0;

      const { connect, emergencyStop } = MockControllerClient.prototype;
      const unanswered = new Set<number>();
      const overlaps = () => [...unanswered].some((at) => at < stoppedAt);
      // 发起或开始连接时，急停之前的请求还没有答复。界面分不清是哪个请求连上的，多停一次也算对。
      let unclear = false;
      /** 同一时刻只能有一个连接，和真实后端一样拒绝其余的。 */
      const accept = (at: number, mode: "gamepad" | "pointer", overlapped = false) => {
        if (LIVE.includes(client.getState().connection)) throw new Error("模拟：设备忙");
        requestedAt = at;
        unclear = overlapped || overlaps();
        return connect.call(client, mode);
      };
      client.connect = async (mode) => {
        const at = ++count;
        const overlapped = overlaps();
        unanswered.add(at);
        try {
          const { latencyMs } = client.faults;
          if (latencyMs > 0) await new Promise((resolve) => setTimeout(resolve, latencyMs / 2));
          return await accept(at, mode, overlapped);
        } finally {
          unanswered.delete(at);
        }
      };
      let byUser = false;
      const needless: number[] = [];
      client.emergencyStop = () => {
        // 自动再停一次，只能是因为急停之前发起的连接现在才连上。
        if (!byUser && !unclear && requestedAt > stoppedAt) needless.push(requestedAt);
        deadline = performance.now() + STOP_TIMEOUT_MS;
        return emergencyStop.call(client);
      };
      const check = () => {
        const { ready, stop } = session.getView();
        const { connection, operating } = client.getState();
        if (connection === "connected" && requestedAt > stoppedAt) [owed, worst] = [false, 0];
        // 说能操作时，设备必须真的连着、空闲，而且是急停之后才要求连接的。
        if (ready) expect({ connection, operating, owed }).toEqual({ connection: "connected", operating: false, owed: false });
        if (stop?.phase === "pending") expect(performance.now()).toBeLessThanOrEqual(deadline);
        expect(needless).toEqual([]);
        if (owed) expect(stop).not.toBeNull();
        if (owed && stop?.phase === "done") expect(stop.result && SEVERITY[stop.result]).toBeGreaterThanOrEqual(worst);
        if (stop?.phase === "done" && stop.reported) expect(client.getState().release).toMatchObject(told(stop));
      };
      session.subscribe(check);

      for (const one of ops) {
        if ("wait" in one) await wait(one.wait);
        else {
          Object.assign(client.faults, one.faults);
          if (one.act === "connect") void session.connect("gamepad");
          else if (one.act === "elsewhere") LIVE.includes(client.getState().connection) || void accept(++count, "gamepad");
          else if (one.act === "disconnect") void session.disconnect();
          else if (one.act === "drop") client.dropLink();
          else if (one.act === "mode") void session.setMode("pointer");
          else {
            stoppedAt = ++count;
            owed = true;
            byUser = true;
            const result = session.emergencyStop();
            byUser = false;
            expect(session.getView().stop).toEqual({ phase: "pending" });
            void result.then((got) => {
              if (owed && got) worst = Math.max(worst, SEVERITY[got]);
            });
          }
          if (one.settle) await wait(0);
        }
        check();
      }

      // 故障排除、等一切有了结果之后，在这个窗口或另一个窗口里重新连接都能恢复。
      Object.assign(client.faults, { latencyMs: 0, stop: "firmwareProcessed", connect: "ok", setMode: "ok" });
      await wait(20_000);
      if (own) await session.connect("gamepad");
      else {
        if (LIVE.includes(client.getState().connection)) await client.disconnect();
        await client.connect("gamepad");
      }
      await wait(0);
      expect(session.getView()).toMatchObject({ ready: true, stop: null });
      session.dispose();
    }),
    { numRuns: 300 },
  );
});
