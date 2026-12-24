import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  INPUT_TTL_MS,
  MAX_LOCK_MS,
  type ControllerButton,
  type ControlMode,
  type SubmitResult,
  type InputSnapshot,
  type StopResult,
} from "../src/client.ts";
import { isNeutral } from "../src/input-hub.ts";
import { describeStop } from "../src/labels.ts";
import { MOCK_EASYCON, MOCK_TWINJOY, MockControllerClient, type MockFaults } from "../src/mock-client.ts";
import {
  DEFAULT_LOCK_MS,
  GamepadSession,
  LOCK_CONFIRM_MS,
  STOP_TIMEOUT_MS,
  SUBMIT_TIMEOUT_MS,
} from "../src/session.ts";
import { describeStop } from "../src/labels.ts";
import { fc } from "./replay.ts";

const wait = (ms: number) => vi.advanceTimersByTimeAsync(ms);

/** 等操作进入后再放行，不猜 Promise 的调度次数。 */
function gate() {
  let enter!: () => void;
  let open!: () => void;
  const entered = new Promise<void>((resolve) => { enter = resolve; });
  const resume = new Promise<void>((resolve) => { open = resolve; });
  return { entered, open, hold: () => { enter(); return resume; } };
}

/** 分别控制请求到达和回复交付。 */
class RecordingClient extends MockControllerClient {
  readonly sent: InputSnapshot[] = [];
  readonly results = new Map<number, SubmitResult>();
  readonly neutralAccepted = new Set<number>();
  request?: ReturnType<typeof gate>;
  reply?: ReturnType<typeof gate>;
  connecting?: ReturnType<typeof gate>;
  connected?: ReturnType<typeof gate>;
  disconnecting?: ReturnType<typeof gate>;
  stopping?: ReturnType<typeof gate>;
  notify?: () => void;

  override subscribe(listener: () => void) {
    this.notify = listener;
    return super.subscribe(listener);
  }

  override async connect(mode: ControlMode) {
    if (this.connecting) {
      // 模拟适配器已发布 connecting，但还没有完成连接。
      vi.spyOn<MockControllerClient, "getState">(this, "getState")
        .mockReturnValueOnce({ ...this.getState(), connection: "connecting", mode });
      this.notify?.();
      await this.connecting.hold();
    }
    await super.connect(mode);
    if (this.connected) await this.connected.hold();
  }

  override async disconnect() {
    if (this.disconnecting) await this.disconnecting.hold();
    return super.disconnect();
  }

  override async emergencyStop() {
    if (this.stopping) await this.stopping.hold();
    return super.emergencyStop();
  }

  override async submit(snapshot: InputSnapshot) {
    this.sent.push(snapshot);
    if (snapshot.seq === 2 && this.request) await this.request.hold();
    const result = await super.submit(snapshot);
    this.results.set(snapshot.seq, result);
    if (snapshot.seq === 2 && this.reply) await this.reply.hold();
    if (result.status === "accepted" && isNeutral(snapshot)) this.neutralAccepted.add(snapshot.generation);
    return result;
  }
}

async function connected(client = new RecordingClient()) {
  const session = new GamepadSession(client);
  await session.connect("gamepad");
  await wait(0);
  expect(session.getView().ready).toBe(true);
  return { client, session };
}

const outputIsNeutral = (client: MockControllerClient) => {
  const { buttons, sticks } = client.output();
  return isNeutral({ buttons, sticks, locks: [] });
};

beforeEach(() => {
  vi.useFakeTimers();
});
afterEach(() => {
  vi.useRealTimers();
});

const BUTTONS = ["a", "zl", "up"] as const;
const SOURCES = ["pointer:1", "pointer:2", "key:KeyA"] as const;
type Op =
  | { op: "press"; source: string; button: ControllerButton }
  | { op: "stick" | "release"; source: string }
  | { op: "wait"; ms: number }
  | { op: "lockMode"; on: boolean }
  | { op: "releaseMomentary" | "releaseAll" | "stop" | "drop" | "connect" | "disconnect" }
  | { op: "faults"; faults: MockFaults };

const source = fc.constantFrom(...SOURCES);
const calm = [
  {
    weight: 6,
    arbitrary: fc.record({ op: fc.constant("press"), source, button: fc.constantFrom(...BUTTONS) }),
  },
  { weight: 3, arbitrary: fc.record({ op: fc.constantFrom("stick", "release"), source }) },
  {
    weight: 4,
    arbitrary: fc.record({
      op: fc.constant("wait"),
      ms: fc.oneof(fc.integer({ min: 0, max: 400 }), fc.constantFrom(1500, 4000, 130_000)),
    }),
  },
  { weight: 2, arbitrary: fc.record({ op: fc.constant("lockMode"), on: fc.boolean() }) },
  { weight: 1, arbitrary: fc.record({ op: fc.constantFrom("releaseMomentary", "releaseAll") }) },
];
const hostile = [
  { weight: 2, arbitrary: fc.record({ op: fc.constantFrom("stop", "drop", "disconnect") }) },
  { weight: 4, arbitrary: fc.record({ op: fc.constant("connect") }) },
  {
    weight: 2,
    arbitrary: fc.record({
      op: fc.constant("faults"),
      faults: fc.record<MockFaults>({
        latencyMs: fc.constantFrom(0, 30, 300, 1200),
        submit: fc.constantFrom("ok", "ok", "ok", "lost", "replyLost", "hang", "busy"),
        stop: fc.constantFrom("firmwareProcessed", "hostWritten", "unconfirmed", "error", "hang"),
        connect: fc.constantFrom("ok", "ok", "fail"),
      }),
    }),
  },
];
const calmOps = fc.array(fc.oneof(...calm) as fc.Arbitrary<Op>, { maxLength: 40 });
const hostileOps = fc.array(fc.oneof(...calm, ...hostile) as fc.Arbitrary<Op>, { maxLength: 40 });

async function apply(session: GamepadSession, client: MockControllerClient, op: Op): Promise<void> {
  switch (op.op) {
    case "press": return session.press(op.source, op.button);
    case "stick": return session.startStick(op.source, "left", 1, 0);
    case "release": return session.release(op.source);
    case "wait": return void (await wait(op.ms));
    case "lockMode": return session.setLockMode(op.on);
    case "releaseMomentary": return session.releaseMomentary();
    case "releaseAll": return session.releaseAll();
    case "stop": return void session.emergencyStop();
    case "drop": return client.dropLink();
    case "connect": return void session.connect("gamepad");
    case "disconnect": return void session.disconnect();
    case "faults": return void Object.assign(client.faults, op.faults);
  }
}

describe("属性：不会卡键", () => {
  it("后端正常时，设备输出恰好等于仍被按住或锁定的键", async () => {
    await fc.assert(
      fc.asyncProperty(calmOps, fc.constantFrom(0, 40, 200), async (ops, latencyMs) => {
        const { client, session } = await connected();
        client.faults.latencyMs = latencyMs;
        const held = new Map<string, string>();
        const locks = new Map<string, number>();
        const forget = (what: string) => {
          for (const [id, target] of held) if (target === what) held.delete(id);
        };
        let lockMode = false;
        for (const op of ops) {
          const now = performance.now();
          for (const [button, until] of locks) if (now >= until) locks.delete(button);
          if (op.op === "press") {
            if (locks.has(op.button)) locks.delete(op.button);
            else if (lockMode) {
              locks.set(op.button, now + DEFAULT_LOCK_MS);
              forget(op.button);
            } else held.set(op.source, op.button);
          } else if (op.op === "stick") {
            forget("stick");
            held.set(op.source, "stick");
          } else if (op.op === "release") held.delete(op.source);
          else if (op.op === "lockMode") lockMode = op.on;
          else if (op.op === "releaseMomentary") held.clear();
          else if (op.op === "releaseAll") {
            held.clear();
            locks.clear();
            lockMode = false;
          }
          await apply(session, client, op);
        }
        await wait(latencyMs + 100);
        const now = performance.now();
        // 刚好处在到期边界的锁定，前后端可以相差一个往返。
        fc.pre([...locks.values()].every((until) => Math.abs(until - now) > 500));
        const expected = new Set([...held.values()].filter((what) => what !== "stick"));
        for (const [button, until] of locks) if (now < until) expected.add(button);
        expect(client.output().buttons).toEqual([...expected].sort());
        expect(client.output().sticks.left.x).toBe([...held.values()].includes("stick") ? 1 : 0);
        session.dispose();
      }),
    );
  }, 60_000);

  it("任意故障、断线、急停与重连交错时，不变量始终成立", async () => {
    await fc.assert(
      fc.asyncProperty(hostileOps, async (ops) => {
        const { client, session } = await connected();
        // 独立追踪授权：以用户意图、客户端成功和中立接收为准，不读取会话的锁态。
        let stopped = false;
        let intent = 0;
        let connectedByUser = -1;
        const connect = client.connect.bind(client);
        vi.spyOn(client, "connect").mockImplementation(async (mode) => {
          const attempt = intent;
          const before = client.getState().generation;
          await connect(mode);
          const state = client.getState();
          if (attempt === intent && state.connection === "connected" && state.generation > before) {
            connectedByUser = state.generation;
          }
        });
        /** 每一代里用户在可用状态下按过的键。 */
        const pressed = new Map<number, Set<string>>();
        const lastSeq = new Map<number, number>();
        let checked = 0;

        for (const op of ops) {
          const before = session.getView();
          const { generation } = before.controller;
          if (op.op === "press" && before.ready) {
            pressed.set(generation, (pressed.get(generation) ?? new Set()).add(op.button));
          }
          if (op.op === "stop" || op.op === "disconnect") {
            intent++;
            connectedByUser = -1;
          }
          if (op.op === "stop") stopped = true;
          await apply(session, client, op);
          if (client.neutralAccepted.has(connectedByUser)) stopped = false;
          if (stopped) expect(session.getView().ready).toBe(false);

          const { input, lockMode } = session.getView();
          if (op.op === "stop" || (op.op === "drop" && before.controller.connection === "connected")) {
            expect(isNeutral(input)).toBe(true);
            expect(lockMode).toBe(false);
          }
          if (op.op === "releaseMomentary") {
            expect(isNeutral({ ...input, locks: [] })).toBe(true);
          }
          for (const snapshot of client.sent.slice(checked)) {
            if (stopped) expect(isNeutral(snapshot)).toBe(true);
            // 不跨代：旧按键和旧锁定不会出现在新连接里。
            const allowed = [...(pressed.get(snapshot.generation) ?? [])];
            for (const button of snapshot.buttons) expect(allowed).toContain(button);
            for (const lock of snapshot.locks) expect(allowed).toContain(lock.button);
            expect(snapshot.seq).toBeGreaterThan(lastSeq.get(snapshot.generation) ?? 0);
            lastSeq.set(snapshot.generation, snapshot.seq);
          }
          checked = client.sent.length;
        }

        // 松开所有来源后，不论故障是否恢复，未锁定的输入都会消失。
        for (const id of SOURCES) session.release(id);
        await wait(INPUT_TTL_MS + 1500);
        const view = session.getView();
        if (!view.releasePending) {
          const locked = view.locks.map((lock) => lock.button);
          for (const button of client.output().buttons) expect(locked).toContain(button);
        }
        expect(client.output().sticks.left).toEqual({ x: 0, y: 0 });
        // 即使故障一直不恢复，锁定也有上限。
        await wait(MAX_LOCK_MS);
        expect(outputIsNeutral(client)).toBe(true);
        expect(isNeutral(session.getView().input)).toBe(true);
        session.dispose();
      }),
      { numRuns: 200 },
    );
  }, 60_000);
});

describe("busy 序号屏障", () => {
  it.each(["锁定", "普通键", "left", "right"] as const)("先拒 3，迟到的 2 不能恢复%s", async (kind) => {
    const { client, session } = await connected();
    client.request = gate();
    if (kind === "left" || kind === "right") session.startStick("s", kind, 1, 0);
    else {
      session.setLockMode(kind === "锁定");
      session.press("k", "a");
    }
    await client.request.entered;
    expect(isNeutral(client.sent[1]!)).toBe(false);
    client.faults.submit = "busy";
    session.releaseAll();
    await wait(0);
    expect(client.results.get(3)).toEqual({ status: "rejected", reason: "busy" });
    expect.soft(client.resumePoint().seq).toBe(3);
    expect.soft(session.getView()).toMatchObject({ ready: false, releasePending: true, locks: [] });
    client.faults.submit = "ok";
    client.request.open();
    await wait(0);
    expect(client.received.map((s) => s.seq)).toEqual([1, 3, 2]);
    expect.soft(client.results.get(2)).toEqual({ status: "rejected", reason: "stale", lastSeq: 3 });
    // 只投影时间，避免重发中立包掩盖旧锁复活。
    for (const dt of [0, 500, 60_000]) {
      const { buttons, sticks } = client.output(performance.now() + dt);
      expect.soft({ buttons, sticks }, String(dt)).toEqual({
        buttons: [],
        sticks: { left: { x: 0, y: 0 }, right: { x: 0, y: 0 } },
      });
    }
    await wait(99);
    expect.soft(session.getView().ready).toBe(false);
    await wait(1);
    expect(client.results.get(4)).toEqual({ status: "accepted" });
    expect(isNeutral(client.sent[3]!)).toBe(true);
    expect(session.getView()).toMatchObject({ ready: true, releasePending: false });
  });

  it("更早或同序号的请求遇 busy 先判旧，不归中、不移动、不续期", async () => {
    const { client, session } = await connected();
    client.request = gate();
    session.press("k", "a");
    await client.request.entered;
    session.press("k", "b");
    await wait(0);
    client.faults.submit = "busy";
    await wait(10);
    client.request.open();
    await wait(0);
    expect(client.results.get(2)).toMatchObject({ reason: "stale" });
    const duplicate = { ...client.sent[2]!, pointer: { x: 100, y: 100 } };
    expect(await client.submit(duplicate)).toMatchObject({ reason: "stale" });
    expect(await client.submit({ ...duplicate, generation: 0, seq: 4 })).toMatchObject({ reason: "notConnected" });
    expect(client.resumePoint()).toMatchObject({ seq: 3, pointer: { x: 0, y: 0 } });
    expect(client.output().buttons).toEqual(["b"]);
    expect(client.output(performance.now() + INPUT_TTL_MS - 10).buttons).toEqual([]);
  });

  it.each(["lost", "ok"] as const)("迟到的 busy 回复不覆盖更新的 %s", async (next) => {
    const { client, session } = await connected();
    client.reply = gate();
    client.faults.submit = "busy";
    session.press("k", "a");
    await client.reply.entered;
    client.faults.submit = next;
    session.press("k", "b");
    await wait(0);
    client.reply.open();
    await wait(0);
    expect(session.getView()).toMatchObject(next === "lost"
      ? { releasePending: true, ready: false, notice: "submitFailed" }
      : { releasePending: false, ready: true, input: { buttons: ["b"] }, notice: null });
  });

  it("持续占用按心跳重试，急停后中立确认也不解锁", async () => {
    const { client, session } = await connected();
    client.faults.submit = "busy";
    session.press("k", "a");
    await wait(0);
    session.release("k");
    session.releaseMomentary();
    await wait(500);
    expect(client.sent).toHaveLength(7);
    expect(client.sent.slice(2).every(isNeutral)).toBe(true);
    client.faults.stop = "error";
    await session.emergencyStop();
    await wait(0);
    expect(client.sent).toHaveLength(8);
    client.faults.submit = "ok";
    await wait(100);
    expect(session.getView()).toMatchObject({ ready: false, releasePending: false, stop: { result: "unconfirmed" } });
  });

  it("notConnected 停表并拒绝同代重入", async () => {
    const { client, session } = await connected();
    const submit = vi.spyOn(client, "submit").mockResolvedValueOnce({ status: "rejected", reason: "notConnected" });
    session.press("k", "a");
    await wait(0);
    client.notify?.();
    await wait(500);
    expect(session.getView().ready).toBe(false);
    expect(submit).toHaveBeenCalledTimes(1);
    expect(vi.getTimerCount()).toBe(0);
    await session.connect("gamepad");
    await wait(0);
    expect(session.getView().ready).toBe(true);
  });
});

describe("累计位移", () => {
  async function pointerSession(dx = 12, dy = -3) {
    const client = new RecordingClient();
    const session = new GamepadSession(client);
    await session.connect("pointer");
    await wait(0);
    session.startPointer("p");
    session.movePointer("p", dx, dy);
    return { client, session };
  }

  async function checkDragRecovery(latencyMs: number, fault: "replyLost" | "lost" | "busy", dragMs = 128) {
    const { client, session } = await pointerSession(10, 0);
    client.faults.latencyMs = latencyMs;
    client.faults.submit = fault;
    await wait(16);
    client.faults.submit = "ok";
    // 保持单向拖动，让故障发生时仍有更新的位移包在途。
    let sawPending = session.getView().releasePending;
    let last = client.output().pointer.x;
    const horizon = Math.max(1500, latencyMs * 4 + 400);
    for (let t = 0; t < horizon; t += 4) {
      if (t < dragMs && t % 16 === 0) session.movePointer("p", 10, 0);
      await wait(4);
      sawPending ||= session.getView().releasePending;
      const { x } = client.output().pointer;
      expect(x).toBeGreaterThanOrEqual(last);
      last = x;
    }
    expect(sawPending).toBe(true);
    if (fault === "replyLost") expect(last).toBeGreaterThan(0);
    expect(session.getView().ready).toBe(true);
    session.dispose();
  }

  it.each([20, 40, 100, 200, 500, 800])("单次回复丢失后不反向移动（%i ms）", async (latencyMs) => {
    await checkDragRecovery(latencyMs, "replyLost", Math.max(128, latencyMs));
  });

  it("在途帧与重发心跳同刻到达，心跳先执行也不能回跳", async () => {
    const { client, session } = await pointerSession(10, 0);
    client.request = gate();
    session.press("k", "a"); // 立即送出含位移的第 2 包，扣到第 100 ms。
    await client.request.entered;
    client.faults.submit = "lost";
    session.release("k");
    await wait(0);
    expect(session.getView().releasePending).toBe(true);
    client.faults.submit = "ok";
    client.faults.latencyMs = 200;
    await wait(100); // 先执行心跳，重发包若已发出，仍需 100 ms 才到后端。
    client.faults.latencyMs = 0;
    client.request.open();
    await wait(0);
    expect(client.output().pointer.x).toBe(10);
    await wait(200);
    expect(client.output().pointer.x).toBe(10);
    expect(client.output().buttons).toEqual([]);
    expect(session.getView().ready).toBe(true);
  });

  it("属性：往返 0–800 ms 时单向拖动遇到故障，恢复不反向移动", async () => {
    await fc.assert(fc.asyncProperty(
      fc.integer({ min: 0, max: 800 }),
      fc.constantFrom("lost", "replyLost", "busy"),
      fc.integer({ min: 0, max: 1024 }),
      checkDragRecovery,
    ));
  }, 60_000);

  it.each(["error", "hang"] as const)("急停未送达（%s）后不反向移动", async (stop) => {
    const { client, session } = await pointerSession(10, 0);
    client.faults.latencyMs = 40;
    await wait(16);
    for (let i = 1; i < 6; i++) {
      session.movePointer("p", 10, 0);
      await wait(16);
    }
    client.faults.stop = stop;
    void session.emergencyStop();
    let last = client.output().pointer.x;
    for (let t = 0; t < 600; t += 4) {
      await wait(4);
      const { x } = client.output().pointer;
      expect(x).toBeGreaterThanOrEqual(last);
      last = x;
    }
    expect(last).toBe(60);
    expect(session.getView().ready).toBe(false);
  });

  it("同代重载不反向移动", async () => {
    const { client, session } = await pointerSession();
    await wait(16);
    session.dispose();
    client.takeOver();
    const next = new GamepadSession(client);
    await wait(0);
    expect(client.output().pointer).toEqual({ x: 12, y: -3 });
    next.startPointer("p");
    next.movePointer("p", 5, 2);
    await wait(16);
    expect(client.output().pointer).toEqual({ x: 17, y: -1 });
  });

  it("合帧前急停失败也要强发中立，且不能带出未发位移", async () => {
    const { client, session } = await pointerSession();
    client.faults.stop = "error";
    await session.emergencyStop();
    session.movePointer("p", 5, 2);
    await wait(16);
    expect(client.sent).toHaveLength(2);
    expect(client.output().pointer).toEqual({ x: 0, y: 0 });
  });

  it.each(["lost", "replyLost", "busy"] as const)("%s 后恢复中立不补发位移", async (fault) => {
    const { client, session } = await pointerSession();
    client.faults.submit = fault;
    await wait(16);
    const before = fault === "replyLost" ? { x: 12, y: -3 } : { x: 0, y: 0 };
    expect(client.output().pointer).toEqual(before);
    client.faults.submit = "ok";
    await wait(150);
    expect(client.output().pointer).toEqual(before);
    session.startPointer("p");
    session.movePointer("p", 5, 2);
    await wait(16);
    expect(client.output().pointer).toEqual({ x: before.x + 5, y: before.y + 2 });
  });
});

describe("失败与恢复", () => {
  it("中立等待期间销毁仍松开锁定", async () => {
    const { client, session } = await connected();
    session.setLockMode(true);
    session.press("k", "zl");
    session.setLockMode(false);
    await wait(0);
    client.faults.submit = "lost";
    session.press("k", "a");
    await wait(0);
    client.faults.submit = "ok";
    expect(session.getView()).toMatchObject({ releasePending: true, locks: [] });
    expect(client.output().buttons).toEqual(["zl"]);
    session.dispose();
    await wait(0);
    expect(client.output().buttons).toEqual([]);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("后端上界领先时，首次恢复就使用比上界更大的序号", async () => {
    const { client, session } = await connected();
    expect(await client.submit({ ...client.sent[0]!, seq: 40 })).toEqual({ status: "accepted" });
    session.press("k", "a");
    await wait(0);
    expect(session.getView().releasePending).toBe(true);
    const upperBound = client.resumePoint().seq;
    await wait(100);
    expect(client.sent.at(-1)!.seq).toBeGreaterThan(upperBound);
    expect(session.getView().ready).toBe(true);
    expect(outputIsNeutral(client)).toBe(true);
  });

  it("销毁使在途重连作废，迟到的连接完成不再刷新会话", async () => {
    const { client, session } = await connected();
    await session.emergencyStop();
    client.connecting = gate();
    const pending = session.connect("gamepad");
    await client.connecting.entered;
    session.dispose();
    const disposed = session.getView();
    client.connecting.open();
    await pending;
    expect(session.getView()).toBe(disposed);
    expect(session.getView().ready).toBe(false);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("销毁时仍在等待断开，切模式流程不得续连", async () => {
    const { client, session } = await connected();
    client.disconnecting = gate();
    const connect = vi.spyOn(client, "connect");
    const pending = session.connect("pointer");
    await client.disconnecting.entered;
    session.dispose();
    const disposed = session.getView();
    client.disconnecting.open();
    await pending;
    expect(connect).not.toHaveBeenCalled();
    expect(session.getView()).toBe(disposed);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("回复丢失后清空输入，并重发中立快照直到被接受", async () => {
    const { client, session } = await connected();
    session.setLockMode(true);
    session.press("pointer:1", "zl");
    await wait(0);
    client.faults.submit = "replyLost";
    session.press("pointer:2", "a");
    await wait(0);
    expect(session.getView()).toMatchObject({
      ready: false,
      releasePending: true,
      notice: "submitFailed",
      locks: [],
    });
    client.faults.submit = "ok";
    await wait(200);
    expect(outputIsNeutral(client)).toBe(true);
    expect(session.getView()).toMatchObject({ ready: true, releasePending: false });
  });

  it("后端一直不回应时按失败处理，不接受新按键", async () => {
    const { client, session } = await connected();
    client.faults.submit = "hang";
    session.press("pointer:1", "a");
    await wait(SUBMIT_TIMEOUT_MS + 100);
    session.press("pointer:1", "b");
    expect(session.getView().ready).toBe(false);
    expect(isNeutral(session.getView().input)).toBe(true);
    client.faults.submit = "ok";
    await wait(SUBMIT_TIMEOUT_MS + 200);
    expect(session.getView().ready).toBe(true);
  });

  it("按住期间持续续发，网络往返不会造成误松", async () => {
    const { client, session } = await connected();
    client.faults.latencyMs = 300;
    session.press("key:KeyA", "a");
    await wait(400);
    for (let elapsed = 0; elapsed < 5000; elapsed += 50) {
      await wait(50);
      expect(client.output().buttons).toEqual(["a"]);
    }
  });

  it("短按产生按下与松开两份快照，不会被合并掉", async () => {
    const { client, session } = await connected();
    const start = client.sent.length;
    session.press("pointer:1", "a");
    session.release("pointer:1");
    expect(client.sent.slice(start).map((snapshot) => snapshot.buttons)).toEqual([["a"], []]);
  });

  it("界面重新载入后沿用后端序号，并先清掉旧锁定", async () => {
    const client = new RecordingClient();
    let dropOldTab!: () => void;
    const crashedClient = {
      getState: () => client.getState(),
      subscribe: (listener: () => void) => {
        dropOldTab = client.subscribe(listener);
        return dropOldTab;
      },
      connect: (mode: ControlMode) => client.connect(mode),
      setMode: (mode: ControlMode) => client.setMode(mode),
      disconnect: () => client.disconnect(),
      submit: (snapshot: InputSnapshot) => client.submit(snapshot),
      reattach: () => client.reattach(),
      emergencyStop: () => client.emergencyStop(),
    };
    const session = new GamepadSession(crashedClient);
    await session.connect("gamepad");
    await wait(0);
    session.setLockMode(true);
    session.press("pointer:1", "zl");
    await wait(0);
    expect(client.output().buttons).toEqual(["zl"]);
    // 旧页面直接消失，没有机会清理；仅切断其回调，模拟进程/标签页已销毁。
    dropOldTab();
    client.takeOver();
    const reloaded = new GamepadSession(client);
    await wait(0);
    expect(client.output().buttons).toEqual([]);
    expect(reloaded.getView().ready).toBe(true);
    // 同代重新接管后，新锁定编号继续递增且真正生效。
    reloaded.setLockMode(true);
    reloaded.press("pointer:1", "a");
    await wait(0);
    expect(client.output().buttons).toEqual(["a"]);
    expect(reloaded.getView().locks).toMatchObject([{ button: "a", confirmed: true }]);
    reloaded.dispose();
  });

  it("接管之前的提交结果迟到时，不影响接管后的输入", async () => {
    const late: (() => void)[] = [];
    let hold = false;
    class LateClient extends RecordingClient {
      override submit(snapshot: InputSnapshot) {
        if (!hold) return super.submit(snapshot);
        this.sent.push(snapshot);
        return new Promise<SubmitResult>((resolve) => {
          late.push(() => resolve({ status: "rejected", reason: "detached" }));
        });
      }
    }
    const { client, session } = await connected(new LateClient());
    hold = true;
    session.press("pointer:1", "a");
    client.takeOver();
    await wait(0);
    hold = false;
    session.press("pointer:1", "b");
    const [old, current] = client.sent.slice(-2);
    expect(old!.attachment).not.toBe(current!.attachment);
    late[0]!();
    await wait(0);
    expect(session.getView().notice).toBeNull();
    await wait(SUBMIT_TIMEOUT_MS + 300);
    expect(session.getView().ready).toBe(true);
  });

  it("一侧与主机断开或重新连上时，清掉按住和锁定，不会随续发重新按下", async () => {
    const { client, session } = await connected();
    session.press("pointer:1", "a");
    session.setLockMode(true);
    session.press("pointer:2", "zl");
    await wait(0);
    expect(client.output().buttons).toEqual(["a", "zl"]);
    client.changeHost();
    expect(session.getView()).toMatchObject({ locks: [], input: { buttons: [] } });
    await wait(1000);
    expect(outputIsNeutral(client)).toBe(true);
    expect(session.getView()).toMatchObject({ ready: true, notice: null });
  });

  it("锁定以后端为准：设备松开或迟迟未生效时不再显示为锁定", async () => {
    const { client, session } = await connected();
    session.setLockMode(true);
    session.press("pointer:1", "zl");
    expect(session.getView().locks).toMatchObject([{ button: "zl", confirmed: false }]);
    await wait(0);
    expect(session.getView().locks).toMatchObject([{ button: "zl", confirmed: true }]);
    client.endLocks();
    expect(session.getView()).toMatchObject({ locks: [], notice: "lockLost" });
    await wait(1000);
    expect(outputIsNeutral(client)).toBe(true);

    // 快照被接受但后端没有激活该锁定时，超时后撤下并提示。
    vi.spyOn(client, "submit").mockResolvedValue({ status: "accepted" });
    session.setLockMode(true);
    session.press("pointer:1", "a");
    await wait(0);
    expect(session.getView().locks).toMatchObject([{ button: "a", confirmed: false }]);
    await wait(LOCK_CONFIRM_MS);
    expect(session.getView()).toMatchObject({ locks: [], notice: "lockLost" });
  });

  it("保持连接切换模式：先松开全部按键，完成后同一代继续使用", async () => {
    const { client, session } = await connected();
    session.setLockMode(true);
    session.press("pointer:1", "zl");
    await wait(0);
    expect(client.output().buttons).toEqual(["zl"]);
    client.faults.latencyMs = 100;
    const switching = session.setMode("pointer");
    expect(session.getView()).toMatchObject({ ready: false, controller: { operating: true, generation: 1 } });
    await wait(100);
    await switching;
    await wait(100);
    expect(session.getView()).toMatchObject({
      ready: true,
      controller: { mode: "pointer", generation: 1, operating: false },
    });
    expect(outputIsNeutral(client)).toBe(true);
  });

  it.each([
    ["invalid", "submitFailed"],
    ["oppositeDirections", "oppositeDirections"],
    ["operating", null],
  ] as const)("提交因 %s 被拒时清空输入并等待中立确认", async (reason, notice) => {
    const { client, session } = await connected();
    vi.spyOn(client, "submit").mockResolvedValueOnce({ status: "rejected", reason });
    session.press("pointer:1", "a");
    await wait(0);
    expect(session.getView()).toMatchObject({ ready: false, releasePending: true, notice });
    expect(isNeutral(session.getView().input)).toBe(true);
  });

  it("凭据被作废后停止提交且不自动抢回控制权", async () => {
    const { client, session } = await connected();
    const reattach = vi.spyOn(client, "reattach");
    vi.spyOn(client, "submit").mockResolvedValueOnce({ status: "rejected", reason: "detached" });
    session.press("pointer:1", "a");
    await wait(0);
    expect(session.getView()).toMatchObject({ ready: false, notice: "detached" });
    await wait(500);
    expect(reattach).not.toHaveBeenCalled();
    expect(session.getView().ready).toBe(false);
  });

  it("换了设备之后，上一台的急停结果不再显示", async () => {
    const { client, session } = await connected();
    await session.emergencyStop();
    client.setDevice(MOCK_TWINJOY);
    expect(session.getView().stop).not.toBeNull();
    client.setDevice(MOCK_EASYCON);
    expect(session.getView().stop).toBeNull();
  });

  it("自动施工占用时清空输入并说明", async () => {
    const { client, session } = await connected();
    client.faults.submit = "busy";
    session.press("pointer:1", "a");
    await wait(0);
    expect(session.getView().notice).toBe("busy");
    expect(isNeutral(session.getView().input)).toBe(true);
  });

  it("设备不支持的按键不会被提交", async () => {
    const { client, session } = await connected(new RecordingClient(MOCK_EASYCON));
    session.press("pointer:1", "c");
    session.setLockMode(true);
    session.press("pointer:1", "leftSl");
    await wait(0);
    expect(client.sent.every(isNeutral)).toBe(true);
  });

  it("切换模式时先松开全部按键，再以新的代数连接", async () => {
    const { client, session } = await connected();
    session.setLockMode(true);
    session.press("pointer:1", "zl");
    await session.connect("pointer");
    await wait(0);
    expect(session.getView().controller).toMatchObject({ mode: "pointer", generation: 2 });
    expect(outputIsNeutral(client)).toBe(true);
    session.startPointer("pointer:1");
    session.movePointer("pointer:1", 12.4, -3);
    await wait(20);
    expect(client.output().pointer).toEqual({ x: 12, y: -3 });
  });
});

describe("急停跨代屏障", () => {
  it.each(["连接先完成", "急停先完成"])("%s：旧 Connected 不能恢复输入或吞掉告警", async (order) => {
    const client = new RecordingClient();
    const session = new GamepadSession(client);
    client.connecting = gate();
    client.stopping = gate();
    client.faults.stop = "error";
    const connecting = session.connect("pointer");
    await client.connecting.entered;
    const unsafe: string[] = [];
    session.subscribe(() => {
      const view = session.getView();
      if (view.ready) unsafe.push(view.stop?.phase ?? "missing");
    });
    const stop = session.emergencyStop();
    await client.stopping.entered;
    const done = { phase: "done", cause: "emergencyStop", result: "unconfirmed" };
    if (order === "急停先完成") {
      client.stopping.open();
      await stop;
      expect(session.getView().controller.connection).toBe("connecting");
      expect.soft(session.getView().stop).toEqual(done);
    }
    client.connecting.open();
    await connecting;
    await wait(0);
    expect(session.getView().controller.connection).toBe("connected");
    if (order === "连接先完成") expect(session.getView().stop?.phase).toBe("pending");
    session.press("key", "a");
    session.setLockMode(true);
    session.press("lock", "b");
    session.startStick("stick", "left", 1, 0);
    session.moveStick("stick", 0, 1);
    session.pressStick("arrow", "right", "up");
    session.startPointer("p");
    session.movePointer("p", 10, 5);
    await wait(16);
    expect.soft(client.sent.every(isNeutral)).toBe(true);
    expect.soft(client.output()).toMatchObject({ buttons: [], pointer: { x: 0, y: 0 } });
    client.stopping.open();
    await stop;
    expect.soft(unsafe).toEqual([]);
    expect(session.getView()).toMatchObject({ ready: false, stop: done, lockMode: false });
  });

  it("切模式等待断开时急停，旧流程不续连", async () => {
    const { session, client } = await connected();
    client.disconnecting = gate();
    const connect = vi.spyOn(client, "connect");
    const switching = session.connect("pointer");
    await client.disconnecting.entered;
    expect(await session.emergencyStop()).toBe("firmwareProcessed");
    client.disconnecting.open();
    await switching;
    expect(connect).not.toHaveBeenCalled();
    expect(session.getView()).toMatchObject({
      ready: false,
      controller: { generation: 1 },
      stop: { cause: "emergencyStop", result: "firmwareProcessed" },
    });
  });

  it.each(["连接", "中立"])("显式重连：%s先返回仍须等待另一项", async (first) => {
    const { session, client } = await connected();
    await session.emergencyStop();
    const hold = gate();
    if (first === "中立") client.connected = hold;
    else {
      const submit = client.submit.bind(client);
      vi.spyOn(client, "submit").mockImplementationOnce(async (snapshot) => {
        const result = await submit(snapshot);
        await hold.hold();
        return result;
      });
    }
    const recovery = session.connect("gamepad");
    await hold.entered;
    await wait(0);
    expect(session.getView()).toMatchObject({ ready: false, stop: { cause: "emergencyStop" } });
    hold.open();
    await recovery;
    await wait(0);
    expect(session.getView()).toMatchObject({ ready: true, stop: null });
  });

  it.each(["失败", "取消", "再次急停"])("重连%s不解除急停", async (reason) => {
    const { session, client } = await connected();
    client.faults.stop = "error";
    await session.emergencyStop();
    await session.disconnect();
    if (reason === "失败") client.faults.connect = "fail";
    client.connecting = gate();
    const recovery = session.connect("gamepad");
    await client.connecting.entered;
    if (reason === "取消") await session.disconnect();
    if (reason === "再次急停") await session.emergencyStop();
    client.connecting.open();
    await recovery;
    await wait(0);
    expect(session.getView()).toMatchObject({ ready: false, stop: { cause: "emergencyStop", result: "unconfirmed" } });
    if (reason === "失败") expect(session.getView().notice).toBe("commandFailed");
  });

  it.each(["同代", "模式错误"])("重连返回%s的已连接状态不能解除急停", async (reason) => {
    const { client, session } = await connected();
    client.faults.stop = "error";
    await session.emergencyStop();
    if (reason === "同代") {
      // 适配器只受理请求，旧连接仍然在线且之前已接受过中立。
      vi.spyOn(client, "disconnect").mockResolvedValueOnce(undefined);
      vi.spyOn(client, "connect").mockResolvedValueOnce(undefined);
    } else {
      const connect = client.connect.bind(client);
      vi.spyOn(client, "connect").mockImplementationOnce(() => connect("pointer"));
    }
    await session.connect("gamepad");
    await wait(0);
    expect(client.getState().connection).toBe("connected");
    expect(client.neutralAccepted.has(client.getState().generation)).toBe(true);
    expect(session.getView()).toMatchObject({ ready: false, stop: { result: "unconfirmed" } });
  });

  it("重连被覆盖时，即使同模式的新代已接受中立，也不借用别人的成功", async () => {
    const { session, client } = await connected();
    await session.emergencyStop();
    const hold = gate();
    vi.spyOn(client, "connect").mockImplementationOnce(async () => {
      await hold.hold();
      throw new Error("本次尝试已作废");
    });
    const recovery = session.connect("gamepad");
    await hold.entered;
    await client.connect("gamepad");
    await wait(0);
    expect(client.neutralAccepted.has(2)).toBe(true);
    hold.open();
    await recovery;
    expect(session.getView()).toMatchObject({ ready: false, stop: { cause: "emergencyStop" } });
  });

  it("模拟端不把被覆盖的连接当作成功", async () => {
    const client = new MockControllerClient();
    const old = client.connect("gamepad");
    await client.connect("pointer");
    await expect(old).rejects.toThrow();
  });

  it("先前急停未确认时，后续急停和普通断开不能降级告警", async () => {
    const { session, client } = await connected();
    client.faults.stop = "error";
    await session.emergencyStop();
    client.faults.stop = "firmwareProcessed";
    await session.emergencyStop();
    await session.disconnect();
    expect(session.getView().stop).toMatchObject({ cause: "emergencyStop", result: "unconfirmed" });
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
    session.press("pointer:1", "a");
    client.faults.stop = injected;
    const result = session.emergencyStop();
    expect(session.getView().stop).toEqual({ phase: "pending" });
    expect(isNeutral(session.getView().input)).toBe(true);
    await wait(STOP_TIMEOUT_MS);
    expect(await result).toBe(shown);
    expect(session.getView().stop).toEqual({ phase: "done", cause: "emergencyStop", result: shown });
    // 急停没有到达后端时，中立快照仍会把设备松开；但须重新连接才能再次操作。
    expect(outputIsNeutral(client)).toBe(true);
    expect(session.getView().ready).toBe(false);
    await session.connect("gamepad");
    await wait(0);
    expect(session.getView()).toMatchObject({ ready: true, stop: null, locks: [] });
  });

  it.each([
    [MOCK_EASYCON, true],
    [MOCK_TWINJOY, false],
  ])("超过时限没有结果时，按设备断线后会不会松键给出警告（%#）", async (device, holds) => {
    const client = new RecordingClient(device);
    const { session } = await connected(client);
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

  it("断线时按无法确认处理", async () => {
    const { client, session } = await connected();
    session.press("pointer:1", "a");
    client.dropLink();
    expect(session.getView().stop).toEqual({
      phase: "done",
      cause: "linkLost",
      result: "unconfirmed",
    });
  });

  it.each(["error", "hang", "unconfirmed"] as const)(
    "连接中急停（%s）且仍处于 connecting 时不吞掉告警",
    async (fault) => {
      const client = new RecordingClient();
      const session = new GamepadSession(client);
      client.connecting = gate();
      const pending = session.connect("gamepad");
      await client.connecting.entered;
      expect(session.getView().controller.connection).toBe("connecting");
      if (fault === "unconfirmed") {
        // 模拟后端 ended() 超过 2.5 s 仍未完成连接而返回 unconfirmed，连接状态仍为 connecting。
        vi.spyOn(client, "emergencyStop").mockResolvedValueOnce("unconfirmed");
      } else {
        client.faults.stop = fault;
      }
      const stop = session.emergencyStop();
      await wait(STOP_TIMEOUT_MS);
      expect(await stop).toBe("unconfirmed");
      expect(session.getView().controller.connection).toBe("connecting");
      expect(session.getView().stop).toEqual({
        phase: "done",
        cause: "emergencyStop",
        result: "unconfirmed",
      });
      client.connecting.open();
      await pending;
      await wait(0);
      expect(session.getView().ready).toBe(false);
      expect(session.getView().stop).toEqual({
        phase: "done",
        cause: "emergencyStop",
        result: "unconfirmed",
      });
    },
  );

  it("连接中正常取消不显示急停告警", async () => {
    const client = new RecordingClient();
    client.faults.latencyMs = 200;
    const session = new GamepadSession(client);
    const pending = session.connect("gamepad");
    expect(session.getView().controller.connection).toBe("connecting");
    const cancelling = session.disconnect();
    await wait(300);
    await cancelling;
    await pending;
    expect(session.getView()).toMatchObject({
      ready: false,
      controller: { connection: "disconnected" },
    });
    expect(describeStop(session.getView())).toBeNull();
  });

  it("急停后重连：connect 先返回、凭据与中立确认后到，须等中立被接受才恢复可用", async () => {
    const { client, session } = await connected();
    await session.emergencyStop();
    const attachGate = gate();
    const origConnect = client.connect.bind(client);
    vi.spyOn(client, "connect").mockImplementationOnce(async (mode) => {
      await origConnect(mode);
      // 模拟适配器已发布新代 connected，但 gamepad_attach 尚未返回凭据。
      const raw = client.getState();
      vi.spyOn(client, "getState").mockReturnValueOnce({ ...raw, attachment: null });
      client.notify?.();
      void attachGate.hold().then(() => client.notify?.());
    });
    const recovery = session.connect("gamepad");
    await attachGate.entered;
    await recovery;
    // connect 已返回，但新代中立尚未确认，绝对不能提前解锁。
    expect(session.getView()).toMatchObject({ ready: false, stop: { cause: "emergencyStop" } });
    attachGate.open();
    await wait(0);
    expect(session.getView()).toMatchObject({ ready: true, stop: null });
  });
});

/** 后端靠它决定多久没有消息算界面失联，隐藏时须在定时器变慢之前就说明。 */
it("界面隐藏和重新显示都立即上报，隐藏期间不丢锁定", async () => {
  const page = Object.assign(new EventTarget(), { hidden: false });
  vi.stubGlobal("document", page);
  try {
    const { client, session } = await connected();
    session.setLockMode(true);
    session.press("pointer:1", "zl");
    expect(client.sent.at(-1)).toMatchObject({ hidden: false, locks: [{ button: "zl" }] });
    for (const hidden of [true, false]) {
      page.hidden = hidden;
      const before = client.sent.length;
      page.dispatchEvent(new Event("visibilitychange"));
      expect(client.sent).toHaveLength(before + 1);
      expect(client.sent.at(-1)).toMatchObject({ hidden, locks: [{ button: "zl" }] });
    }
    session.dispose();
    const before = client.sent.length;
    page.dispatchEvent(new Event("visibilitychange"));
    expect(client.sent).toHaveLength(before);
  } finally {
    vi.unstubAllGlobals();
  }
});
