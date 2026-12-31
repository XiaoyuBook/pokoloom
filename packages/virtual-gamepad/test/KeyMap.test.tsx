// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { useState } from "react";
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CONTROLLER_BUTTONS, type ControlMode } from "../src/client.ts";
import { KeyMap } from "../src/KeyMap.tsx";
import { MOCK_EASYCON, MOCK_TWINJOY, MockControllerClient } from "../src/mock-client.ts";
import { GamepadSession } from "../src/session.ts";
import {
  ACTIONS,
  DEFAULT_SETTINGS,
  actionLabel,
  canBind,
  findAction,
  type Action,
  type PadSettings,
} from "../src/settings.ts";
import { fc } from "./replay.ts";

let client: MockControllerClient;
let session: GamepadSession;
let settings: PadSettings;
const recording = vi.fn();

function Host({ mode }: { mode: ControlMode }) {
  const [current, change] = useState(DEFAULT_SETTINGS);
  settings = current;
  return <KeyMap session={session} mode={mode} settings={current} onChange={change} onRecording={recording} />;
}
const show = (mode: ControlMode = "gamepad", device = MOCK_TWINJOY) => {
  client.setDevice(device);
  return render(<Host mode={mode} />);
};
const key = (action: Action) =>
  screen.getByRole<HTMLButtonElement>("button", { name: new RegExp(`^${actionLabel(action)}：`) });
const button = (name: string | RegExp) => screen.getByRole("button", { name });
const type = (code: string) => fireEvent.keyDown(document.body, { code });
const says = () => screen.getByRole("status").textContent;

beforeEach(() => {
  recording.mockClear();
  client = new MockControllerClient();
  session = new GamepadSession(client);
});
afterEach(() => {
  cleanup();
  session.dispose();
});

describe("改键位", () => {
  it("点手柄上的键，再按要用的键；等待期间让宿主把键盘还给电脑", () => {
    show();
    fireEvent.click(key("a"));
    expect(says()).toMatch(/「A」.*现在是 L/);
    expect(recording.mock.calls).toEqual([[true]]);
    type("KeyM");
    expect(settings.keys.gamepad.a).toBe("KeyM");
    expect(settings.keys.pointer).toEqual(DEFAULT_SETTINGS.keys.pointer);
    expect(recording.mock.calls).toEqual([[true], [false]]);
    expect(key("a").textContent).toContain("M");
  });

  it("这个键已有用处时先问，不直接抢走", () => {
    show();
    fireEvent.click(key("a"));
    type("KeyK");
    expect(settings).toEqual(DEFAULT_SETTINGS);
    expect(says()).toMatch(/K 正用来按「B」/);
    fireEvent.click(button("改给「A」"));
    expect(settings.keys.gamepad).toMatchObject({ a: "KeyK", b: null });

    fireEvent.click(key("x"));
    type("KeyK");
    fireEvent.click(button("取消"));
    expect(settings.keys.gamepad).toMatchObject({ a: "KeyK", x: "KeyI" });
  });

  it("正在问要不要抢过来时，按 Esc 只收回这个问题，外面的信纸不会跟着收走", () => {
    show();
    fireEvent.click(key("a"));
    type("KeyK");
    const outside = vi.fn();
    document.body.addEventListener("keydown", outside);
    const press = (init: KeyboardEventInit) => fireEvent.keyDown(document.activeElement!, init);
    press({ key: "Tab", code: "Tab" });
    expect(outside).toHaveBeenCalledTimes(1);
    press({ key: "Escape", code: "Escape" });
    document.body.removeEventListener("keydown", outside);
    expect(outside).toHaveBeenCalledTimes(1);
    expect(says()).toMatch(/^点手柄上的键/);
    expect(settings).toEqual(DEFAULT_SETTINGS);
  });

  it("留给电脑的键不接受，可以接着换一个", () => {
    show();
    fireEvent.click(key("a"));
    for (const code of ["Tab", "ControlLeft", "F5", "MetaLeft", ""]) {
      type(code);
      expect(says()).toMatch(/换一个/);
    }
    type("Numpad5");
    expect(settings.keys.gamepad.a).toBe("Numpad5");
    expect(recording.mock.calls).toEqual([[true], [false]]);
  });

  it.each([
    ["按 Esc", () => type("Escape")],
    ["按原来的键", () => type("KeyL")],
    ["点取消", () => fireEvent.click(button("取消"))],
    ["窗口失去焦点", () => fireEvent.blur(window)],
  ])("%s 时不改，也不再等待", (_, cancel) => {
    show();
    fireEvent.click(key("a"));
    cancel();
    type("KeyM");
    expect(settings).toEqual(DEFAULT_SETTINGS);
    expect(recording.mock.calls).toEqual([[true], [false]]);
  });

  it("等待期间离开页面或换模式，也不再等待", () => {
    const { rerender, unmount } = show();
    fireEvent.click(key("a"));
    rerender(<Host mode="pointer" />);
    expect(recording.mock.calls).toEqual([[true], [false]]);
    type("KeyM");
    expect(settings).toEqual(DEFAULT_SETTINGS);
    fireEvent.click(key("a"));
    unmount();
    expect(recording.mock.calls).toEqual([[true], [false], [true], [false]]);
  });

  it("可以清除，恢复默认后还能撤销", () => {
    show();
    fireEvent.click(key("a"));
    fireEvent.click(button("清除"));
    expect(settings.keys.gamepad.a).toBeNull();
    fireEvent.click(button("恢复默认"));
    expect(settings).toEqual(DEFAULT_SETTINGS);
    fireEvent.click(button("撤销"));
    expect(settings.keys.gamepad.a).toBeNull();
    // 已经没有键可清除。
    fireEvent.click(key("a"));
    expect(screen.queryByRole("button", { name: "清除" })).toBeNull();
  });

  it("属性：随便怎么点和按，一个键都只对应一个动作，另一种模式不受影响", async () => {
    const step = fc.oneof(
      fc.constantFrom(...ACTIONS).map((action) => ({ choose: action })),
      fc.constantFrom("KeyA", "KeyL", "KeyM", "Tab", "Escape", "Space").map((code) => ({ code })),
      fc.constantFrom(/^改给/, "清除", "取消", "恢复默认", "撤销").map((name) => ({ name })),
    );
    await fc.assert(
      fc.property(fc.array(step, { maxLength: 25 }), (steps) => {
        show();
        for (const one of steps) {
          if ("choose" in one) fireEvent.click(key(one.choose));
          else if ("code" in one) type(one.code);
          else {
            const found = screen.queryByRole("button", { name: one.name });
            if (found) fireEvent.click(found);
          }
          const { gamepad, pointer } = settings.keys;
          expect(pointer).toEqual(DEFAULT_SETTINGS.keys.pointer);
          for (const action of ACTIONS) {
            const code = gamepad[action];
            if (code !== null) expect([canBind(code), findAction(gamepad, code)]).toEqual([true, action]);
          }
        }
        cleanup();
        // 开始了几次等待，就结束几次。
        const calls = recording.mock.calls.map(([on]) => on as boolean);
        expect(calls).toEqual(calls.map((_, index) => index % 2 === 0));
        expect(calls.length % 2).toBe(0);
        recording.mockClear();
      }),
      { numRuns: 60 },
    );
  }, 30_000);
});

describe("显示", () => {
  it("手柄上的每个键和摇杆的每个方向都能设置，都有名称", () => {
    show();
    for (const action of ACTIONS) expect(key(action).disabled).toBe(false);
  });

  it("设备正在收到的键会亮，摇杆按方向亮", async () => {
    show();
    await act(() => session.connect("gamepad"));
    act(() => client.hold({ buttons: ["zl", "ls"], sticks: { left: { x: -0.5, y: 0.5 }, right: { x: 0, y: -1 } } }));
    const lit = ACTIONS.filter((action) => key(action).dataset.on);
    expect(lit).toEqual(["zl", "ls", "leftStickUp", "leftStickLeft", "rightStickDown"]);
  });

  it("设备没有的键不能设置，并说明原因", () => {
    show("gamepad", MOCK_EASYCON);
    const { buttons } = MOCK_EASYCON.capabilities;
    for (const name of CONTROLLER_BUTTONS) expect(key(name).disabled).toBe(!buttons.includes(name));
    expect(key("c").title).toMatch(/普通手柄，没有这些按键/);
  });

  // 摇杆帽上的标签在正中间，窄的时候「左 Shift」会盖住两旁的 A 和 D。
  it("按下摇杆用的键名字长时，推左推右的标签往两边让", () => {
    show();
    const aside = () =>
      (["leftStickLeft", "leftStickRight", "rightStickLeft", "rightStickRight"] as const).map((action) =>
        Math.sign(Number(key(action).style.getPropertyValue("--tag-x"))),
      );
    expect(aside()).toEqual([0, 0, 0, 0]);
    fireEvent.click(key("ls"));
    type("ShiftLeft");
    expect(aside()).toEqual([-1, 1, 0, 0]);
  });

  it("只在用鼠标时才有鼠标的设置和 Tab 的说明", () => {
    show();
    expect(screen.queryByRole("region", { name: "鼠标" })).toBeNull();
    expect(screen.getByLabelText("固定的键").textContent).not.toMatch(/Tab/);
    cleanup();
    show("pointer");
    expect(screen.getByRole("region", { name: "鼠标" })).toBeTruthy();
    expect(screen.getByLabelText("固定的键").textContent).toMatch(/Tab/);
  });
});

describe("鼠标", () => {
  const mouse = () => within(screen.getByRole("region", { name: "鼠标" }));

  it("每个键都能改动作或不用；手柄图上标出由鼠标来按的键", () => {
    show("pointer");
    // ZR 没有设键盘上的键。
    expect(key("zr").textContent).toContain("鼠标右键");
    fireEvent.change(mouse().getByLabelText("鼠标右键"), { target: { value: "x" } });
    fireEvent.change(mouse().getByLabelText("滚轮向上"), { target: { value: "" } });
    expect(settings.mouse).toEqual({ ...DEFAULT_SETTINGS.mouse, right: "x", wheelUp: null });
    expect(key("zr").textContent).not.toContain("鼠标右键");
    expect(settings.keys).toEqual(DEFAULT_SETTINGS.keys);
  });

  it("中键拖动、指针速度可以改，恢复默认时一起恢复", () => {
    show("pointer");
    expect(mouse().getByLabelText("鼠标中键单击")).toBeTruthy();
    fireEvent.click(mouse().getByRole("checkbox"));
    expect(mouse().getByLabelText("鼠标中键")).toBeTruthy();
    fireEvent.change(mouse().getByLabelText("指针速度"), { target: { value: "2.5" } });
    expect(settings).toMatchObject({ middleDrag: false, gain: 2.5 });
    fireEvent.click(button("恢复默认"));
    expect(settings).toEqual(DEFAULT_SETTINGS);
  });
});
