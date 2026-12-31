// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  CONTROLLER_BUTTONS,
  type ControllerState,
  type HeldInput,
  type PadNotice,
  type PadState,
} from "../src/client.ts";
import { describePad, describeStop } from "../src/labels.ts";
import { MOCK_EASYCON, MOCK_TWINJOY, MockControllerClient, MockPadClient } from "../src/mock-client.ts";
import { Pad } from "../src/Pad.tsx";
import { GamepadSession, type SessionView, type StopView } from "../src/session.ts";
import { fc } from "./replay.ts";

// jsdom 不排版，说不出哪个位置上是谁。
document.elementFromPoint = () => null;

let client: MockControllerClient;
let session: GamepadSession;
let pad: MockPadClient;

async function open(device = MOCK_TWINJOY, mode: ControllerState["mode"] = "gamepad") {
  client = new MockControllerClient(device);
  session = new GamepadSession(client);
  pad = new MockPadClient();
  await session.connect(mode);
  return render(<Pad session={session} pad={pad} size="m" />);
}
const root = () => document.querySelector<HTMLElement>(".pl-pad")!;
const stage = () => document.querySelector(".pl-pad-stage")!;
const art = () => screen.getByRole("img");
const status = () => screen.getByRole("status").textContent;
const set = (patch: Partial<PadState>) => act(() => pad.set(patch));
const hold = (held: Partial<HeldInput>) => act(() => client.hold(held));

/** 在 `target` 上按下、移动、松开。 */
function press(target: Element, button: number, ...path: [number, number][]) {
  const at = (x: number, y: number) => ({ button, pointerId: 1, screenX: 500 + x, screenY: 500 + y });
  fireEvent.pointerDown(target, at(0, 0));
  for (const [x, y] of path) fireEvent.pointerMove(target, at(x, y));
  fireEvent.pointerUp(target, at(...(path.at(-1) ?? [0, 0])));
}

const NOTICES: (PadNotice | null)[] = [
  null, "elevated", "away", "lost", "notConnected", "operating", "occupied", "windowSilent", "typing", "mouseIdle",
];

beforeEach(() => {
  // jsdom 没有实现。
  HTMLElement.prototype.setPointerCapture ??= () => {};
});
afterEach(() => {
  cleanup();
  session.dispose();
});

describe("手势", () => {
  it("左键单击在继续和暂停之间切换", async () => {
    await open();
    press(stage(), 0);
    press(stage(), 0);
    expect(pad.calls).toEqual([["drag", true], ["enter", "keys"], ["drag", true], ["enter", "paused"]]);
  });

  it.each([0, 2])("用 %i 号键拖动窗口，松手时不算单击", async (button) => {
    await open();
    press(stage(), button, [1, 2], [3, 4], [40, 0], [41, 0]);
    expect(pad.calls).toEqual([["drag", true], ["drag", false], ["drag", false], ["drag", false]]);
    // 之后的单击照常。
    pad.calls.length = 0;
    press(stage(), button, [1, 1]);
    expect(pad.calls.at(-1)).toEqual(button === 0 ? ["enter", "keys"] : ["reset"]);
  });

  it("中键关闭，不会拖动", async () => {
    await open();
    press(stage(), 1, [30, 30]);
    expect(pad.calls).toEqual([["close"]]);
  });

  it("被系统打断的拖动不再继续", async () => {
    await open();
    fireEvent.pointerDown(stage(), { button: 0, pointerId: 1 });
    fireEvent.pointerCancel(stage(), { pointerId: 1 });
    fireEvent.pointerMove(stage(), { pointerId: 1, screenX: 90, screenY: 0 });
    fireEvent.pointerUp(stage(), { button: 0, pointerId: 1 });
    expect(pad.calls).toEqual([["drag", true]]);
  });

  it("点按钮时只做按钮的事，右键仍能拖动", async () => {
    await open();
    fireEvent.pointerEnter(root());
    const close = screen.getByRole("button", { name: "关闭虚拟手柄" });
    press(close, 0);
    fireEvent.click(close);
    expect(pad.calls).toEqual([["close"]]);
    press(close, 2, [20, 0]);
    expect(pad.calls.slice(1)).toEqual([["drag", true], ["drag", false]]);
  });
});

describe("急停按钮", () => {
  const stop = () => screen.getByRole<HTMLButtonElement>("button", { name: "急停" });
  /** 真浏览器发出的鼠标事件。`button` 是刚变的键，没有变时是 -1；`buttons` 是此刻按着的。 */
  const mouse = (
    type: "pointerDown" | "pointerMove",
    target: Element,
    button: number,
    buttons: number,
    [clientX, clientY]: readonly number[] = [0, 0],
  ) => act(async () => fireEvent[type](target, { pointerId: 1, pointerType: "mouse", button, buttons, clientX, clientY }));
  async function connected() {
    await open();
    return vi.spyOn(client, "emergencyStop");
  }

  it("按下就停，不等松开；松开后的那次单击不算，停过了还能再按", async () => {
    const sent = await connected();
    await mouse("pointerDown", stop(), 0, 1);
    expect(sent).toHaveBeenCalledOnce();
    await act(async () => fireEvent.click(stop(), { detail: 1 }));
    expect(sent).toHaveBeenCalledOnce();
    await mouse("pointerDown", stop(), 0, 1);
    expect(sent).toHaveBeenCalledTimes(2);
  });

  it("键盘和读屏软件触发的点击也停", async () => {
    const sent = await connected();
    await act(async () => fireEvent.click(stop()));
    expect(sent).toHaveBeenCalledOnce();
  });

  it("右键按着时再按左键也停，指针归悬浮窗接管时按位置算", async () => {
    const sent = await connected();
    vi.spyOn(document, "elementFromPoint").mockImplementation((x, y) => (x === 190 && y === 170 ? stop() : stage()));
    await mouse("pointerDown", stage(), 2, 2, [60, 60]);
    await mouse("pointerMove", root(), 0, 3, [60, 170]);
    expect(sent).not.toHaveBeenCalled();
    await mouse("pointerMove", root(), 0, 3, [190, 170]);
    expect(sent).toHaveBeenCalledOnce();
    // 松开左键时，报告的也是左键变了。
    await mouse("pointerMove", root(), 0, 2, [190, 170]);
    expect(sent).toHaveBeenCalledOnce();
  });

  it("右键、中键，和按着左键从上面拖过去，都不停", async () => {
    const sent = await connected();
    await mouse("pointerDown", stop(), 2, 2);
    await mouse("pointerDown", stop(), 1, 4);
    await mouse("pointerMove", stop(), -1, 1);
    expect(sent).not.toHaveBeenCalled();
  });

  it("没有连接时按不动，连上以后才行", async () => {
    const sent = await connected();
    await act(async () => session.disconnect());
    expect(stop().disabled).toBe(true);
    await mouse("pointerDown", stop(), 0, 1);
    expect(sent).not.toHaveBeenCalled();
    await act(async () => session.connect("gamepad"));
    await mouse("pointerDown", stop(), 0, 1);
    expect(sent).toHaveBeenCalledOnce();
  });
});

describe("指着悬浮窗时的工具", () => {
  it("可以换控制方式、打开主窗口和急停，移开后收起", async () => {
    await open();
    expect(screen.queryByRole("button", { name: "键鼠" })).toBeNull();
    fireEvent.pointerEnter(root());
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "键鼠" })));
    expect(client.getState().mode).toBe("pointer");
    fireEvent.click(screen.getByRole("button", { name: "打开主窗口" }));
    expect(pad.calls).toEqual([["showMain"]]);
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "急停" })));
    expect(client.getState().connection).toBe("stopped");
    fireEvent.pointerLeave(root());
    expect(screen.queryByRole("button", { name: "打开主窗口" })).toBeNull();
    expect(screen.getByRole("button", { name: "急停" })).toBeTruthy();
  });

  it("设备没有鼠标模式时不能选，并说明原因", async () => {
    await open(MOCK_EASYCON);
    fireEvent.pointerEnter(root());
    const pointer = screen.getByRole<HTMLButtonElement>("button", { name: "键鼠" });
    expect(pointer.disabled).toBe(true);
    expect(pointer.title).toMatch(/没有鼠标模式/);
  });

  it("鼠标归主机期间，光标停在窗口里也不算指着它", async () => {
    await open(MOCK_TWINJOY, "pointer");
    fireEvent.pointerEnter(root());
    set({ grab: "all" });
    expect(screen.queryByRole("button", { name: "关闭虚拟手柄" })).toBeNull();
    expect(status()).toMatch(/Tab 取回鼠标/);
    set({ grab: "keys" });
    expect(screen.getByRole("button", { name: "关闭虚拟手柄" })).toBeTruthy();
  });
});

describe("显示", () => {
  const lit = () => [...document.querySelectorAll("[data-on]")].map((key) => key.getAttribute("data-button"));

  it("每个键只点亮自己", async () => {
    await open();
    for (const button of CONTROLLER_BUTTONS) {
      hold({ buttons: [button] });
      expect(lit()).toEqual([button]);
    }
    hold({});
    expect(lit()).toEqual([]);
    expect(art().getAttribute("aria-label")).toBe("没有按下的键");
  });

  it("摇杆帽朝推的方向移动，上为正", async () => {
    await open();
    const cap = (side: number) => document.querySelectorAll(".pl-pad-stick-cap")[side]!;
    hold({ sticks: { left: { x: -1, y: 0.5 }, right: { x: 0, y: 0 } } });
    expect([cap(0).getAttribute("cx"), cap(0).getAttribute("cy")]).toEqual(["-20", "-10"]);
    expect(document.querySelectorAll("[data-tilted]")).toHaveLength(1);
    expect(art().getAttribute("aria-label")).toBe("推着左摇杆");
  });

  it("一直标明是模拟设备，真设备没有这个标记", async () => {
    await open({ ...MOCK_TWINJOY, simulated: true });
    expect(screen.getByText("模拟设备")).toBeTruthy();
    // 提示盖住手柄时也看得到。
    set({ notice: "typing" });
    expect(screen.getByRole("alert")).toBeTruthy();
    expect(screen.getByText("模拟设备")).toBeTruthy();
    cleanup();
    await open({ ...MOCK_TWINJOY, simulated: false });
    expect(screen.queryByText("模拟设备")).toBeNull();
  });

  it("设备没有的键画成一圈小点", async () => {
    await open(MOCK_EASYCON);
    const missing = [...document.querySelectorAll("[data-missing]")].map((key) => key.getAttribute("data-button"));
    expect(missing.toSorted()).toEqual(["c", "leftSl", "leftSr", "rightSl", "rightSr"]);
  });

  it("鼠标移动时，手柄下面的图纸朝反方向走，走再远也不会跳出一格", async () => {
    await open(MOCK_TWINJOY, "pointer");
    const shift = () => {
      const transform = document.querySelector("pattern")!.getAttribute("patternTransform")!;
      return /translate\((\S+) (\S+)\)/.exec(transform)!.slice(1).map(Number) as [number, number];
    };
    set({ grab: "all", moved: { x: 40, y: -8 } });
    expect(shift()).toEqual([-10, 2]);
    await fc.assert(
      fc.property(fc.maxSafeInteger(), fc.maxSafeInteger(), (x, y) => {
        set({ moved: { x, y } });
        return shift().every((distance) => Math.abs(distance) < 28);
      }),
    );
  }, 30_000);
});

/** 用户只看得到悬浮窗，所以每种状态都要说清楚：现在归谁、为什么停下、接下来做什么。 */
describe("属性：提示说的和实际做的一致", () => {
  const states = fc.record({
    device: fc.constantFrom(MOCK_TWINJOY, MOCK_EASYCON),
    mode: fc.constantFrom("gamepad", "pointer"),
    connection: fc.constantFrom("connected", "connected", "connected", "connecting", "disconnected", "stopped"),
    operating: fc.boolean(),
    occupied: fc.boolean(),
    grab: fc.constantFrom("paused", "keys", "all"),
    notice: fc.constantFrom(...NOTICES),
    pointerAsleep: fc.boolean(),
    result: fc.constantFrom(null, "firmwareProcessed", "hostWritten", "unconfirmed"),
    cause: fc.constantFrom("emergencyStop", "disconnect", "linkLost"),
    error: fc.constantFrom(null, "与设备的连接中断。请检查连接线。"),
    // 现在的状态之前按过急停，还没有重新连上。
    halted: fc.boolean(),
  } as const);

  it("说单击能做什么，单击就做什么；没说的时候单击没有动作", async () => {
    await open();
    await fc.assert(
      fc.property(states, (state) => {
        const { device, mode, connection, operating, occupied, grab, notice, pointerAsleep, error, result } = state;
        const halted = connection === "stopped" || (connection !== "connected" && state.halted);
        // 急停后报告的不是这次急停，就是以前没有确认松键的记录。
        const cause = halted && result === "firmwareProcessed" ? "emergencyStop" : state.cause;
        // 不能操作时，后端已经暂停。
        const usable = connection === "connected" && !operating && !occupied;
        const actual = !usable ? "paused" : mode === "gamepad" && grab === "all" ? "keys" : grab;
        act(() => {
          // 每次都从刚连上的设备开始。
          const generation = client.getState().generation + 1;
          const release = result && { generation, cause, result };
          client.set({ device, connection: "connected", generation, operating: false, occupied: false, release: null });
          if (halted) client.set({ connection: "stopped", release });
          client.set({ mode, connection, operating, occupied, error, release });
          client.hold({ pointerAsleep });
          pad.set({ grab: actual, notice });
        });
        const text = status()!;
        const report = screen.queryByRole("alert")?.textContent ?? "";
        pad.calls.length = 0;
        press(stage(), 0);
        const [, action] = pad.calls;
        if (/单击继续/.test(text)) expect(action).toEqual(["enter", "keys"]);
        else if (/单击交出鼠标/.test(text)) expect(action).toEqual(["enter", "all"]);
        else if (/单击打开主窗口/.test(text)) expect(action).toEqual(["showMain"]);
        // 键盘归主机时，Esc 和 Tab 才起作用。
        else if (actual === "keys") expect(text).toMatch(mode === "pointer" ? /Tab 交出鼠标/ : /Esc 关闭/);
        else if (actual === "all") expect(text).toMatch(/Tab 取回鼠标|晃一下鼠标/);
        else expect([text, action]).toEqual([expect.stringMatching(/^(正在连接|设备处理中请稍候|自动施工中)$/), undefined]);
        // 不能操作、又不是在等一件马上会完成的事，就要说明原因。
        const waiting = (connection === "connecting" && (!halted || result === null)) || (connection === "connected" && operating);
        const ownPause = usable && (notice === null || notice === "mouseIdle");
        expect(report === "").toBe(waiting || ownPause || actual !== "paused");
        // 松键没有得到确认时，警告不能被别的说明代替；没有结果时说出断开的原因。
        if (connection === "disconnected" || halted) {
          if (result === "unconfirmed") expect(report).toMatch(/断开设备电源|拔掉开发板的电/);
          if (result === null && connection !== "connecting") expect(report).toMatch(halted ? /没有发送过任何按键/ : (error ?? /重新连接/));
        }
      }),
    );
  }, 30_000);

  it("按住 Esc 时说明松手和按住各会怎样；急停开始后换成急停的结果", async () => {
    await open();
    set({ grab: "paused", stopping: true });
    expect(status()).toBe("按住急停松手关闭");
    // 指着悬浮窗时也看得到，不被工具栏挡住。
    fireEvent.pointerEnter(root());
    expect(status()).toBe("按住急停松手关闭");
    expect(screen.queryByRole("button", { name: "关闭虚拟手柄" })).toBeNull();
    client.faults.stop = "hang";
    act(() => void session.emergencyStop());
    expect(screen.queryByText("按住急停")).toBeNull();
    set({ stopping: false });
    fireEvent.pointerLeave(root());
    expect(status()).toBe("正在急停");
  });

  it("每种停下的原因各有各的说法：换走桌面和收不到按键不混为一谈", async () => {
    await open();
    const view = session.getView();
    const next = (notice: PadNotice) => describePad(view, { grab: "paused", notice, stopping: false }, false).card!.next;
    const reasons = NOTICES.filter((notice) => notice !== null && notice !== "mouseIdle");
    expect(new Set(reasons.map(next)).size).toBe(reasons.length);
    expect(next("away")).toMatch(/锁屏/);
    expect(next("lost")).toMatch(/收不到键盘和鼠标/);
    // 没有证实的原因不说。
    expect(next("lost")).not.toMatch(/锁屏|远程桌面|权限/);
  });

  it("设备可能还按着键时，用最重的警告盖过别的说明", async () => {
    await open(MOCK_EASYCON);
    act(() => {
      pad.set({ notice: "notConnected" });
      client.dropLink();
    });
    const alert = screen.getByRole("alert");
    expect(alert.dataset.alarm).toBe("true");
    expect(alert.textContent).toMatch(/按键很可能还按着.*拔掉开发板的电/);
    expect(status()).toMatch(/单击打开主窗口/);
  });

  it("急停等待结果时不说已经松开", async () => {
    await open();
    client.faults.stop = "hang";
    vi.useFakeTimers();
    try {
      fireEvent.click(screen.getByRole("button", { name: "急停" }));
      expect(screen.getByRole("alert").textContent).toMatch(/还不能确定按键已松开/);
      await act(() => vi.advanceTimersByTimeAsync(3000));
      // 后端没有响应，连接看上去还在，也不能叫用户继续。
      expect(client.getState().connection).toBe("connected");
      expect(screen.getByRole("alert").dataset.alarm).toBe("true");
      press(stage(), 0);
      expect(status()).toMatch(/已急停.*单击打开主窗口/);
      expect(pad.calls.at(-1)).toEqual(["showMain"]);
    } finally {
      vi.useRealTimers();
    }
  });
});

const CAUSES = ["emergencyStop", "disconnect", "linkLost"] as const;
const RESULTS = ["firmwareProcessed", "hostWritten", "unconfirmed", null] as const;

/** 清空输入、写出指令都不等于松开，只有固件的回报能这么说。 */
it("没有固件的回报时，任何状态下都不说按键已经松开；没有确认的警告在重新连上之前一直在", () => {
  const { device } = new MockControllerClient().getState();
  const stops: (StopView | null)[] = [
    null,
    { phase: "pending" },
    ...CAUSES.flatMap((cause) =>
      RESULTS.flatMap((result) =>
        [true, false].map((holdsOnLinkLoss) => ({ phase: "done", cause, result, holdsOnLinkLoss, reported: true }) as const),
      ),
    ),
  ];
  const either = [true, false];
  for (const connection of ["disconnected", "connecting", "connected", "stopped"] as const)
    for (const stop of stops)
      for (const operating of either)
        for (const occupied of either)
          for (const mode of ["gamepad", "pointer"] as const) {
            const controller = { connection, generation: 1, operating, occupied, mode, device, release: null, error: null };
            const view: SessionView = { controller, ready: false, stop, failed: false };
            const said = describeStop(view);
            for (const [grab, stopping] of [["paused", false], ["paused", true], ["keys", false], ["all", false]] as const)
              for (const notice of NOTICES) {
                const { label, hint, card } = describePad(view, { grab, notice, stopping }, false);
                const text = [label, hint, card?.title, card?.next, said?.title, said?.next].join("\n");
                const where = JSON.stringify({ connection, stop, operating, occupied, mode, grab, notice, stopping });
                expect(text.replaceAll("不能确定按键已松开", ""), where).not.toMatch(/松开了|已松开|已经松/);
                const result = stop?.phase === "done" ? stop.result : undefined;
                expect(/固件已处理/.test(text), where).toBe(result === "firmwareProcessed" && said !== null);
                if (result === "unconfirmed") expect(card, where).toMatchObject({ title: said?.title, alarm: true });
                if (connection === "connecting" && result === null) expect(text, where).not.toMatch(/取消/);
              }
          }
});
