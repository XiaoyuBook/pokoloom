import { GamepadSession } from "@pokoloom/virtual-gamepad";
import { MockControllerClient } from "@pokoloom/virtual-gamepad/mock";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { App } from "../App";
import { CaptureController } from "./capture";
import type { CaptureView, SourceGroup } from "./types";

const GROUPS: SourceGroup[] = [
  { kind: "obsWindow", items: [{ id: 1, name: "窗口投影（秘密场景）" }], failed: false },
  { kind: "mediaFoundation", items: [], failed: true },
  { kind: "testPattern", items: [{ id: 2, name: "" }], failed: false },
];

/** 按 Rust 端的约定回应。取画面的请求留在 `asked` 里，由测试决定何时答复。 */
class Backend {
  view: CaptureView = { version: 1, generation: 0, phase: "idle", source: null, error: null, unreleased: false };
  groups = GROUPS;
  started: unknown[] = [];
  stops = 0;
  asked: { after: number; generation: number; reply: (data: ArrayBuffer) => void; fail: (error: unknown) => void }[] = [];
  #closeEpoch = 0;

  constructor() {
    vi.stubGlobal("isTauri", true);
    mockIPC((command, args) => this.#serve(command, args as Record<string, unknown>), { shouldMockEvents: true });
  }
  push(patch: Partial<CaptureView>) {
    this.view = { ...this.view, ...patch, version: this.view.version + 1 };
    return act(() => emit("capture", this.view));
  }
  live(source: CaptureView["source"] = "obsWindow") {
    return this.push({ phase: "live", source, generation: this.view.generation + 1, error: null });
  }
  #serve(command: string, args: Record<string, unknown>): unknown {
    switch (command) {
      case "get_snapshot":
        return { workspace: { catalog: null, blueprint: null }, editor: { catalog: null, blueprint: null } };
      case "begin_close_session":
        return ++this.#closeEpoch;
      case "capture_state":
        return this.view;
      case "capture_sources":
        return this.groups;
      case "capture_start":
        this.started.push(args.source);
        return (this.view = { ...this.view, version: this.view.version + 1, generation: 1, phase: "opening", source: "obsWindow", error: null });
      case "capture_stop":
        this.stops++;
        return undefined;
      case "capture_frame":
        return new Promise((reply, fail) => {
          this.asked.push({ after: args.after as number, generation: args.generation as number, reply, fail });
        });
      default:
        return undefined;
    }
  }
}
function frame(seq: number, age = 5): ArrayBuffer {
  const data = new Uint8Array(20);
  new Uint32Array(data.buffer, 0, 4).set([seq, age, 1280, 720]);
  return data.buffer;
}

let backend: Backend;
let session: GamepadSession;
let drawn = 0;
let cleared = 0;
let closed = 0;
const answer = (data: ArrayBuffer) => act(async () => backend.asked.at(-1)!.reply(data));
const requests = () => backend.asked.length;
const EMPTY = new ArrayBuffer(0);
const pause = (ms: number) => act(() => new Promise((resolve) => setTimeout(resolve, ms)));
const cover = () => screen.getByLabelText("主机画面").closest(".pl-app-capture-frame")!;
const show = async (route = "gamepad", client = new MockControllerClient()) => {
  location.hash = `#/${route}`;
  session = new GamepadSession(client);
  render(<App gamepad={session} capture={new CaptureController()} />);
  await screen.findByText(/^画面来源$/, { exact: false });
};

beforeEach(() => {
  drawn = cleared = closed = 0;
  vi.stubGlobal("scrollTo", () => {});
  vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
  vi.stubGlobal("createImageBitmap", async () => ({ close: () => void closed++ }));
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
    clearRect: () => void cleared++,
    drawImage: () => void drawn++,
  } as never);
  localStorage.clear();
  backend = new Backend();
});
afterEach(() => {
  cleanup();
  session.dispose();
  clearMocks();
  vi.unstubAllGlobals();
});

it("不自动开始；窗口标题只出现在来源列表里", async () => {
  await show();
  const select = await screen.findByLabelText<HTMLSelectElement>("画面来源");
  await waitFor(() => expect(select.disabled).toBe(false));
  const start = screen.getByRole<HTMLButtonElement>("button", { name: "开始" });
  expect(start.disabled).toBe(true);
  expect(screen.getByText(/没能列出采集卡/)).toBeTruthy();
  expect(backend.started).toEqual([]);
  await userEvent.selectOptions(select, "窗口投影（秘密场景）");
  await userEvent.click(start);
  expect(backend.started).toEqual([1]);
  expect(within(screen.getByLabelText("设备状态")).getByText("正在打开")).toBeTruthy();
  await backend.live();
  expect(document.body.textContent).not.toContain("秘密场景");
  expect(JSON.stringify({ ...localStorage })).not.toContain("秘密场景");
});

it("同一时刻只请求一帧，画完才取下一帧", async () => {
  await show();
  await backend.live();
  await waitFor(() => expect(requests()).toBe(1));
  await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
  expect(requests()).toBe(1);
  await answer(frame(7));
  await waitFor(() => expect(requests()).toBe(2));
  expect(backend.asked[1]!.after).toBe(7);
  expect(drawn).toBe(1);
  // 重复或更旧的画面不画。
  await answer(frame(7));
  await waitFor(() => expect(requests()).toBe(3));
  expect(drawn).toBe(1);
  // 每张画面用完就释放，不等垃圾回收。
  expect(closed).toBe(1);
});

it("传输卡住超过 1 秒时压暗画面并说明，即使后端仍说正常", async () => {
  await show();
  await backend.live();
  await waitFor(() => expect(requests()).toBe(1));
  await answer(frame(1));
  await waitFor(() => expect(screen.getByText(/帧\/秒/)).toBeTruthy());
  expect(cover().hasAttribute("data-stale")).toBe(false);
  await waitFor(() => expect(within(cover() as HTMLElement).getByText("画面已停")).toBeTruthy(), { timeout: 2500 });
  expect(cover().hasAttribute("data-stale")).toBe(true);
  expect(screen.queryByText(/帧\/秒/)).toBeNull();
  // 顶栏也不能还说正在采集。
  await waitFor(() => expect(within(screen.getByLabelText("设备状态")).getByText("画面已停")).toBeTruthy());
  await answer(EMPTY);
  await waitFor(() => expect(requests()).toBe(3));
  await answer(frame(2));
  await waitFor(() => expect(cover().hasAttribute("data-stale")).toBe(false));
  await waitFor(() => expect(within(screen.getByLabelText("设备状态")).getByText("正在采集")).toBeTruthy());
  // 迟到很久的旧画面不算恢复。
  await waitFor(() => expect(within(cover() as HTMLElement).getByText("画面已停")).toBeTruthy(), { timeout: 2500 });
  await answer(frame(3, 5000));
  await act(() => new Promise((resolve) => setTimeout(resolve, 400)));
  expect(cover().hasAttribute("data-stale")).toBe(true);
});

it("路上耽搁的画面按请求发出的时刻算新旧，慢送到的不算实时", async () => {
  await show();
  await backend.live();
  await waitFor(() => expect(requests()).toBe(1));
  await answer(frame(1));
  await waitFor(() => expect(cover().hasAttribute("data-stale")).toBe(false));
  await waitFor(() => expect(requests()).toBe(2));
  await pause(3000);
  await answer(frame(2, 30));
  for (let i = 0; i < 6; i++) {
    expect(cover().hasAttribute("data-stale")).toBe(true);
    await pause(100);
  }
}, 10_000);

it("每一帧都慢 3 秒时，任何时候都不显示为实时", async () => {
  await show();
  await backend.live();
  const samples: boolean[] = [];
  const sample = async () => {
    await pause(50);
    samples.push(cover().hasAttribute("data-stale"));
  };
  for (let seq = 1; seq <= 3; seq++) {
    await waitFor(() => expect(requests()).toBe(seq));
    // 分段等待，界面才会在途中更新。
    for (let i = 0; i < 60; i++) await sample();
    await answer(frame(seq, 30));
  }
  for (let i = 0; i < 12; i++) await sample();
  expect(samples.length).toBeGreaterThan(100);
  expect(samples).not.toContain(false);
}, 20_000);

it("答复很快，但画面本身是很早以前采集的，也不算实时", async () => {
  await show();
  await backend.live();
  for (let seq = 1; seq <= 4; seq++) {
    await waitFor(() => expect(requests()).toBe(seq));
    await answer(frame(seq, 1500));
    await pause(260);
    expect(cover().hasAttribute("data-stale")).toBe(true);
  }
});

it("后端说画面已停时立刻照办，不等自己发现", async () => {
  await show();
  await backend.live();
  await waitFor(() => expect(requests()).toBe(1));
  await answer(frame(1));
  await waitFor(() => expect(cover().hasAttribute("data-stale")).toBe(false));
  await backend.push({ phase: "stalled" });
  expect(cover().hasAttribute("data-stale")).toBe(true);
  expect(within(cover() as HTMLElement).getByText("画面已停")).toBeTruthy();
});

it.each<[string, () => void]>([
  ["立刻答复没有画面", () => backend.asked.at(-1)!.reply(EMPTY)],
  ["出错", () => backend.asked.at(-1)!.fail("broken")],
])("%s时隔一会儿再问，不空转", async (_, respond) => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  await show();
  await backend.live();
  await waitFor(() => expect(requests()).toBe(1));
  const before = requests();
  let last = 0;
  const reply = setInterval(() => {
    if (requests() === last) return;
    last = requests();
    respond();
  }, 1);
  await pause(400);
  clearInterval(reply);
  expect(requests() - before).toBeLessThanOrEqual(4);
});

it("画面一直解不开时说明，不会一直显示正在载入，顶栏也不说正在采集", async () => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  vi.stubGlobal("createImageBitmap", async () => Promise.reject(new Error("broken")));
  await show();
  await backend.live();
  let seq = 0;
  const reply = setInterval(() => backend.asked.at(-1)?.reply(frame(++seq)), 20);
  expect(within(cover() as HTMLElement).getByText("正在载入画面")).toBeTruthy();
  await waitFor(() => expect(within(cover() as HTMLElement).getByText("画面没能显示出来")).toBeTruthy(), { timeout: 5000 });
  clearInterval(reply);
  await waitFor(() => expect(within(screen.getByLabelText("设备状态")).queryByText("正在采集")).toBeNull());
}, 8000);

it("打开和等首帧用了很久，刚出画面时不说显示不出来", async () => {
  await show();
  await backend.push({ phase: "opening", source: "mediaFoundation", generation: 1 });
  await pause(4000);
  await backend.push({ phase: "live" });
  for (let i = 0; i < 10; i++) {
    expect(screen.queryByText("画面没能显示出来")).toBeNull();
    expect(within(screen.getByLabelText("设备状态")).queryByText("画面已停")).toBeNull();
    await pause(100);
  }
}, 10_000);

it("离开画面所在的页面后，顶栏不再沿用页面看到的情况", async () => {
  await show();
  await backend.live();
  await waitFor(() => expect(requests()).toBe(1));
  await answer(frame(1));
  const bar = () => within(screen.getByLabelText("设备状态"));
  await waitFor(() => expect(bar().getByText("画面已停")).toBeTruthy(), { timeout: 2500 });
  await act(async () => {
    location.hash = "#/settings";
  });
  await waitFor(() => expect(screen.queryByLabelText("主机画面")).toBeNull());
  expect(bar().getByText("正在采集")).toBeTruthy();
});

it("设备没有释放时，和故障原因一起说明；没有故障时单独说明", async () => {
  await show();
  await backend.live("mediaFoundation");
  await backend.push({ phase: "failed", error: "frames_stopped" });
  expect(screen.queryByText(/没能确认.*已释放/)).toBeNull();
  await backend.push({ unreleased: true });
  expect(screen.getAllByText(/超过 5 秒没有新画面/).length).toBeGreaterThan(0);
  expect(screen.getByText(/没能确认.*已释放/).parentElement!.textContent).toMatch(/能正常打开就不用处理.*打不开.*重启 PokoLoom/);
  await backend.push({ phase: "idle", error: null });
  expect(screen.getByText(/没能确认.*已释放/)).toBeTruthy();
});

it("查不到投影窗口属于哪个程序时，说明要用相同权限运行", async () => {
  backend.groups = [{ kind: "obsWindow", items: [], failed: true }, ...GROUPS.slice(1).map((group) => ({ ...group, failed: false }))];
  await show();
  const hint = await screen.findByText(/以相同权限运行/);
  expect(hint.textContent).not.toMatch(/没能列出/);
  // 采集卡也没列出时，两件事都要说。
  backend.groups = [backend.groups[0]!, { kind: "mediaFoundation", items: [], failed: true }];
  await userEvent.click(screen.getByRole("button", { name: "刷新来源" }));
  await waitFor(() => expect(hint.textContent).toMatch(/以相同权限运行.*没能列出采集卡（Media Foundation）/));
});

it("没有画面时鼠标模式仍有位移区，采集开始后改在画面上拖", async () => {
  const client = new MockControllerClient();
  await show("gamepad", client);
  await act(() => session.connect("pointer"));
  const pad = () => screen.queryByRole("img", { name: /位移区/ });
  const hint = () => screen.queryByText(/在画面上拖动/);
  await waitFor(() => expect(pad()).toBeTruthy());
  expect(hint()).toBeNull();
  await backend.live();
  expect(pad()).toBeNull();
  expect(hint()).toBeTruthy();
  await backend.push({ phase: "failed", error: "window_closed" });
  expect(pad()).toBeTruthy();
  expect(hint()).toBeNull();
});

it("页面不可见或切走时不再请求，回来后继续", async () => {
  await show();
  await backend.live();
  await waitFor(() => expect(requests()).toBe(1));
  const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
  act(() => void document.dispatchEvent(new Event("visibilitychange")));
  await answer(frame(1));
  await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
  expect(requests()).toBe(1);
  hidden.mockReturnValue(false);
  act(() => void document.dispatchEvent(new Event("visibilitychange")));
  await waitFor(() => expect(requests()).toBe(2));
  location.hash = "#/home";
  await screen.findByRole("heading", { level: 1, name: "首页" });
  await answer(frame(2));
  await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
  expect(requests()).toBe(2);
  expect(backend.stops).toBe(0);
  expect(within(screen.getByLabelText("设备状态")).getByText("正在采集")).toBeTruthy();
});

it("中断时留着压暗的最后一帧，说明原因，并可重新选择", async () => {
  await show();
  await backend.live();
  await waitFor(() => expect(requests()).toBe(1));
  await answer(frame(1));
  await waitFor(() => expect(screen.getByText(/帧\/秒/)).toBeTruthy());
  await backend.push({ phase: "failed", error: "window_minimized" });
  expect(cover().hasAttribute("data-stale")).toBe(true);
  expect(within(cover() as HTMLElement).getByText("OBS 窗口已最小化")).toBeTruthy();
  expect(await screen.findByLabelText("画面来源")).toBeTruthy();
  expect(within(screen.getByLabelText("设备状态")).getByText("已中断")).toBeTruthy();
  // 主动停止后不留旧画面。
  await backend.push({ phase: "idle", error: null });
  expect(screen.queryByLabelText("主机画面")).toBeNull();
});

it("换来源时先清掉旧画面；迟到的旧状态不会盖掉新状态", async () => {
  await show();
  await backend.live();
  await waitFor(() => expect(requests()).toBe(1));
  await answer(frame(1));
  await waitFor(() => expect(drawn).toBe(1));
  const old = backend.view;
  const before = cleared;
  await backend.live("directShow");
  expect(cleared).toBe(before + 1);
  expect(cover().hasAttribute("data-stale")).toBe(true);
  await backend.push({ phase: "failed", error: "source_lost" });
  await act(() => emit("capture", old));
  expect(within(screen.getByLabelText("设备状态")).getByText("已中断")).toBeTruthy();
});

it("彩条始终标明是测试画面", async () => {
  await show();
  await backend.live("testPattern");
  expect(screen.getByText("测试画面，不是主机画面")).toBeTruthy();
  expect(within(screen.getByLabelText("设备状态")).getByText("测试画面")).toBeTruthy();
  await backend.push({ phase: "stalled" });
  expect(within(screen.getByLabelText("设备状态")).getByText("测试画面已停")).toBeTruthy();
});

it("取画面一直失败或没有答复时，手柄和急停照常可用", async () => {
  const client = new MockControllerClient();
  await show("gamepad", client);
  vi.spyOn(console, "error").mockImplementation(() => {});
  await backend.live();
  await waitFor(() => expect(requests()).toBe(1));
  await act(async () => backend.asked[0]!.fail("broken"));
  await act(() => session.connect("gamepad"));
  await waitFor(() => expect(session.getView().ready).toBe(true));
  fireEvent.keyDown(document.body, { code: "KeyO" });
  await waitFor(() => expect(client.output().buttons).toHaveLength(1));
  await userEvent.click(screen.getByRole("button", { name: /急停/ }));
  await waitFor(() => expect(session.getView().stop).toMatchObject({ phase: "done" }));
  expect(client.output().buttons).toEqual([]);
});

it("鼠标模式下在画面上拖动产生相对位移，按钮照常可点", async () => {
  const client = new MockControllerClient();
  await show("gamepad", client);
  await backend.live();
  await act(() => session.connect("pointer"));
  await waitFor(() => expect(session.getView().ready).toBe(true));
  const picture = screen.getByLabelText("主机画面");
  const at = (x: number, y: number) => ({ pointerId: 1, button: 0, clientX: x, clientY: y });
  fireEvent.pointerDown(picture, at(400, 300));
  fireEvent.pointerMove(picture, at(430, 290));
  fireEvent.pointerUp(picture, at(430, 290));
  await waitFor(() => expect(client.output().pointer.x).toBeGreaterThan(0));
  const { pointer } = session.getView().input;
  expect(pointer.y).toBeLessThan(0);
  const button = screen.getByRole("button", { name: "停止采集" });
  fireEvent.pointerDown(button, at(10, 10));
  fireEvent.pointerMove(button, at(90, 90));
  expect(session.getView().input.pointer).toEqual(pointer);
  await userEvent.click(button);
  expect(backend.stops).toBe(1);
});

it("布局选择会记住；设置页也能选来源", async () => {
  await show();
  await backend.live();
  await userEvent.click(screen.getByRole("button", { name: "画面优先" }));
  expect(document.querySelector(".pl-sheet")!.getAttribute("data-screen")).toBe("screen");
  expect(localStorage.getItem("pokoloom.gamepad.emphasis")).toBe("screen");
  await backend.push({ phase: "idle" });
  location.hash = "#/settings";
  await screen.findByRole("heading", { level: 1, name: "设备与设置" });
  expect(await screen.findByLabelText("画面来源")).toBeTruthy();
});

it("取不到 2D 上下文时不能仍报正在采集，不推进帧号，且释放每个 ImageBitmap；恢复后回到实时", async () => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  let created = 0;
  vi.stubGlobal("createImageBitmap", async () => {
    created++;
    return { close: () => void closed++ };
  });
  let hasContext = false;
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(() =>
    hasContext
      ? ({
          clearRect: () => void cleared++,
          drawImage: () => void drawn++,
        } as never)
      : null,
  );
  await show();
  await backend.live();
  await waitFor(() => expect(requests()).toBe(1));
  await answer(frame(5));
  await waitFor(() => expect(requests()).toBe(2), { timeout: 2000 });
  // 未绘制成功，不得推进 after，且位图必须关闭。
  expect(backend.asked[1]!.after).toBe(0);
  expect(drawn).toBe(0);
  expect(closed).toBe(created);
  expect(cover().hasAttribute("data-stale")).toBe(true);
  expect(screen.queryByText(/帧\/秒/)).toBeNull();
  await waitFor(() => expect(within(screen.getByLabelText("设备状态")).queryByText("正在采集")).toBeNull());

  // 恢复 2D 上下文后，能正常绘制并推进 after。
  hasContext = true;
  await answer(frame(6));
  await waitFor(() => expect(drawn).toBe(1));
  await waitFor(() => expect(requests()).toBe(3));
  expect(backend.asked[2]!.after).toBe(6);
  expect(closed).toBe(created);
  await waitFor(() => expect(cover().hasAttribute("data-stale")).toBe(false));
  await waitFor(() => expect(within(screen.getByLabelText("设备状态")).getByText("正在采集")).toBeTruthy());
}, 8000);

it("drawImage 抛错时必释 ImageBitmap 且不推进帧号，持续超 1 秒转已停，恢复后回到实时", async () => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  let created = 0;
  vi.stubGlobal("createImageBitmap", async () => {
    created++;
    return { close: () => void closed++ };
  });
  let shouldThrow = false;
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
    clearRect: () => void cleared++,
    drawImage: () => {
      if (shouldThrow) throw new Error("draw failed");
      drawn++;
    },
  } as never);
  await show();
  await backend.live();
  await waitFor(() => expect(requests()).toBe(1));
  await answer(frame(1));
  await waitFor(() => expect(screen.getByText(/帧\/秒/)).toBeTruthy());
  expect(closed).toBe(created);

  // 开始抛错：每次绘制抛错都必须 close 位图、不得推进 after，持续超过 1 秒后界面与顶栏转「画面已停」。
  shouldThrow = true;
  await waitFor(() => expect(requests()).toBe(2));
  await answer(frame(2));
  await waitFor(() => expect(requests()).toBe(3), { timeout: 2000 });
  expect(backend.asked[2]!.after).toBe(1);
  expect(closed).toBe(created);
  await answer(frame(3));
  await waitFor(() => expect(requests()).toBe(4), { timeout: 2000 });
  expect(backend.asked[3]!.after).toBe(1);
  expect(closed).toBe(created);
  await waitFor(() => expect(within(cover() as HTMLElement).getByText("画面已停")).toBeTruthy(), { timeout: 2500 });
  expect(cover().hasAttribute("data-stale")).toBe(true);
  expect(screen.queryByText(/帧\/秒/)).toBeNull();
  await waitFor(() => expect(within(screen.getByLabelText("设备状态")).getByText("画面已停")).toBeTruthy());

  // 恢复绘制后，界面与顶栏回到实时。
  shouldThrow = false;
  await answer(frame(4));
  await waitFor(() => expect(drawn).toBe(2));
  await waitFor(() => expect(requests()).toBe(5));
  expect(backend.asked[4]!.after).toBe(4);
  expect(closed).toBe(created);
  await waitFor(() => expect(cover().hasAttribute("data-stale")).toBe(false));
  await waitFor(() => expect(within(screen.getByLabelText("设备状态")).getByText("正在采集")).toBeTruthy());
}, 10_000);

it("来源 A 释放超时后切到来源 B，虚拟手柄页、设置页和顶栏仍可见未释放提醒，且顶栏不暴露设备名", async () => {
  await show();
  await backend.live("mediaFoundation");
  await backend.push({ phase: "failed", error: "frames_stopped", unreleased: true });
  expect(screen.getByText(/没能确认.*已释放/)).toBeTruthy();

  // 切换到来源 B（OBS 窗口）正常出图，unreleased 仍为 true。
  await backend.live("obsWindow");
  await waitFor(() => expect(requests()).toBe(2));
  await answer(frame(1));
  await waitFor(() => expect(screen.getByText(/帧\/秒/)).toBeTruthy());
  expect(screen.getByText(/没能确认.*已释放/)).toBeTruthy();
  const statusBar = screen.getByLabelText("设备状态");
  expect(statusBar.textContent).toContain("未释放");
  expect(statusBar.textContent).not.toContain("秘密");
  expect(document.body.textContent).not.toContain("秘密");

  // 切到设置页，运行态下同样可见未释放提醒。
  location.hash = "#/settings";
  await screen.findByRole("heading", { level: 1, name: "设备与设置" });
  expect(screen.getByText(/没能确认.*已释放/)).toBeTruthy();
  expect(screen.getByLabelText("设备状态").textContent).not.toContain("秘密");
});

it("任意交错的上下文缺失、绘制抛错与正常绘制序列均不泄漏 ImageBitmap，且仅在绘制成功后推进 after", async () => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  let created = 0;
  vi.stubGlobal("createImageBitmap", async () => {
    created++;
    return { close: () => void closed++ };
  });
  let mode: "ok" | "nullCtx" | "throwDraw" = "nullCtx";
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(() =>
    mode === "nullCtx"
      ? null
      : ({
          clearRect: () => void cleared++,
          drawImage: () => {
            if (mode === "throwDraw") throw new Error("gpu error");
            drawn++;
          },
        } as never),
  );
  await show();
  await backend.live();

  const sequence: ("ok" | "nullCtx" | "throwDraw")[] = [
    "nullCtx",
    "ok",
    "throwDraw",
    "nullCtx",
    "ok",
    "throwDraw",
    "ok",
  ];
  let expectedAfter = 0;
  let expectedDrawn = 0;
  for (let index = 0; index < sequence.length; index++) {
    const step = sequence[index]!;
    const seq = index + 10;
    mode = step;
    await waitFor(() => expect(requests()).toBe(index + 1), { timeout: 2000 });
    expect(backend.asked[index]!.after).toBe(expectedAfter);
    await answer(frame(seq));
    await waitFor(() => expect(requests()).toBe(index + 2), { timeout: 2000 });
    if (step === "ok") {
      expectedAfter = seq;
      expectedDrawn++;
    }
    expect(backend.asked[index + 1]!.after).toBe(expectedAfter);
    expect(drawn).toBe(expectedDrawn);
    expect(closed).toBe(created);
  }
}, 10_000);
