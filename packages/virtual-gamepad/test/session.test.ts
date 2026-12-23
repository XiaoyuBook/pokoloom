import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  INPUT_TTL_MS,
  MAX_LOCK_MS,
  type ControllerButton,
  type InputSnapshot,
  type StopResult,
} from "../src/client.ts";
import { isNeutral } from "../src/input-hub.ts";
import { MOCK_EASYCON, MockControllerClient, type MockFaults } from "../src/mock-client.ts";
import {
  DEFAULT_LOCK_MS,
  GamepadSession,
  STOP_TIMEOUT_MS,
  SUBMIT_TIMEOUT_MS,
} from "../src/session.ts";
import { fc } from "./replay.ts";

const wait = (ms: number) => vi.advanceTimersByTimeAsync(ms);

/** 记录前端发出的每一份快照，不论模拟设备是否收到。 */
class RecordingClient extends MockControllerClient {
  readonly sent: InputSnapshot[] = [];
  override submit(snapshot: InputSnapshot) {
    this.sent.push(snapshot);
    return super.submit(snapshot);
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
        const stopped = new Set<number>();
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
          if (op.op === "stop") stopped.add(generation);
          await apply(session, client, op);

          const { input, lockMode } = session.getView();
          if (op.op === "stop" || (op.op === "drop" && before.controller.connection === "connected")) {
            expect(isNeutral(input)).toBe(true);
            expect(lockMode).toBe(false);
          }
          if (op.op === "releaseMomentary") {
            expect(isNeutral({ ...input, locks: [] })).toBe(true);
          }
          for (const snapshot of client.sent.slice(checked)) {
            // 急停之后，本代不再发出任何非中立快照。
            if (stopped.has(snapshot.generation)) expect(isNeutral(snapshot)).toBe(true);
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

describe("失败与恢复", () => {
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
    const { client, session } = await connected();
    session.setLockMode(true);
    session.press("pointer:1", "zl");
    await wait(0);
    expect(client.output().buttons).toEqual(["zl"]);
    // 旧页面直接消失，没有机会清理。
    const reloaded = new GamepadSession(client);
    await wait(0);
    expect(client.output().buttons).toEqual([]);
    expect(reloaded.getView().ready).toBe(true);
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
});
