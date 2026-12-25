// @vitest-environment jsdom
import { act } from "react";
import { type Root, createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { type EditorHost, EditorSession, ISLAND_SIZE, IslandEditor, demoIsland, vec } from "../src";
import { sampleCatalog } from "./helpers";

// jsdom 没有 WebGL，这里同时验证三维画面不可用时，规划仍能编辑和保存。

let session: EditorSession;
let container: HTMLElement;
let root: Root;
const host = {
  openBlueprint: vi.fn<EditorHost["openBlueprint"]>(),
  saveBlueprint: vi.fn<EditorHost["saveBlueprint"]>(),
  openAssetPack: vi.fn<EditorHost["openAssetPack"]>(),
};

const mount = () => act(async () => root.render(<IslandEditor session={session} host={host} />));
const button = (name: string) =>
  [...container.querySelectorAll("button")].find(
    (b) => b.getAttribute("aria-label") === name || b.textContent?.startsWith(name),
  )!;
const click = (name: string) => act(async () => button(name).click());
const key = (target: Element, value: string, init: KeyboardEventInit = {}) =>
  act(async () => {
    target.dispatchEvent(new KeyboardEvent("keydown", { key: value, bubbles: true, ...init }));
  });

beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.spyOn(console, "error").mockImplementation(() => {});
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  session = EditorSession.empty(sampleCatalog, vec(6, 3, 6));
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
  await mount();
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

describe("编辑器界面", () => {
  it("三维画面不可用时说明原因，仍可保存", async () => {
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("无法显示三维画面");
    host.saveBlueprint.mockResolvedValueOnce(true);
    await click("保存");
    expect(host.saveBlueprint).toHaveBeenCalledWith(session.exportBlueprint());
  });

  it("岛上的规划没有画面时，不提示去点岛", async () => {
    await act(async () =>
      root.render(<IslandEditor session={EditorSession.island(sampleCatalog)} host={host} />),
    );
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("无法显示三维画面");
    expect(container.textContent).not.toContain("点岛上任意一处");
  });

  it("打开失败时提示原因并保留计划，取消时没有变化", async () => {
    session.hover(vec(1, 0, 1));
    session.apply();
    const before = session.exportBlueprint();
    host.openBlueprint.mockResolvedValueOnce("{}");
    await click("打开");
    expect(container.querySelector(".pl-message")?.textContent).toContain("打开失败");
    expect(session.exportBlueprint()).toBe(before);
    await act(async () => session.dismissNotice());
    host.openBlueprint.mockResolvedValueOnce(null);
    await click("打开");
    expect(container.querySelector(".pl-message")).toBeNull();
  });

  it("取消保存不算已保存", async () => {
    await act(async () => {
      session.hover(vec(1, 0, 1));
      session.apply();
    });
    host.saveBlueprint.mockResolvedValueOnce(false);
    await click("保存");
    expect(container.querySelector(".pl-status")?.textContent).toContain("未保存");
    host.saveBlueprint.mockResolvedValueOnce(true);
    await click("保存");
    expect(container.querySelector(".pl-status")?.textContent).not.toContain("未保存");
  });

  it("保存期间又有改动时，仍算未保存", async () => {
    session.hover(vec(1, 0, 1));
    session.apply();
    host.saveBlueprint.mockImplementationOnce(async () => {
      session.hover(vec(3, 0, 3));
      session.apply();
      return true;
    });
    await click("保存");
    expect(session.state.dirty).toBe(true);
  });

  it("尺寸按宽、高、深的顺序显示", async () => {
    expect(container.querySelector(".pl-status")?.textContent).toContain("6×3×6");
    expect(button("石灯笼（普通款）").textContent).toContain("1×2×1");
    await act(async () => {
      session.choose("decor_stone_dup");
      session.hover(vec(1, 0, 1));
      session.apply();
      session.selectVisible();
    });
    expect(container.querySelector(".pl-selection")?.textContent).toContain("宽 1 高 2 深 1");
  });

  it("宿主接管新建时，当前会话保持不变", async () => {
    const newPlan = vi.fn<NonNullable<EditorHost["newPlan"]>>(async () => {});
    await act(async () => root.render(<IslandEditor session={session} host={{ ...host, newPlan }} />));
    const { plan } = session.state;
    const form = container.querySelector("dialog form")!;
    const submit = () =>
      act(async () => form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })));
    await submit();
    expect(newPlan.mock.lastCall![0].bounds.size).toEqual(ISLAND_SIZE);
    expect(newPlan.mock.lastCall![0].terrain).toBe(demoIsland());

    const blank = [...form.querySelectorAll("label")].find((l) => l.textContent!.includes("空白平台"))!;
    await act(async () => blank.click());
    await submit();
    expect(newPlan.mock.lastCall![0].bounds.size).toEqual(vec(24, 8, 24));
    expect(newPlan.mock.lastCall![0].terrain).not.toBe(demoIsland());
    expect(session.state.plan).toBe(plan);
  });

  it("旧导出完成后不清掉新编辑的脏标记", async () => {
    let finish!: (saved: boolean) => void;
    host.saveBlueprint.mockImplementationOnce(
      () => new Promise<boolean>((resolve) => (finish = resolve)),
    );
    await act(async () => {
      button("保存").click();
      await Promise.resolve();
    });
    await act(async () => {
      session.hover(vec(1, 0, 1));
      session.apply();
    });
    await act(async () => finish(true));
    expect(session.state.dirty).toBe(true);
  });

  it("快捷键撤销重做，输入框里打字不触发快捷键", async () => {
    await act(async () => {
      session.hover(vec(1, 0, 1));
      session.apply();
    });
    const view = container.querySelector(".pl-viewport")!;
    await key(view, "z", { ctrlKey: true });
    expect(session.state.plan.pieces.size).toBe(0);
    await key(view, "Z", { ctrlKey: true, shiftKey: true });
    expect(session.state.plan.pieces.size).toBe(1);
    await key(container.querySelector('input[type="search"]')!, "v");
    expect(session.state.tool).toBe("place");
    await key(view, "v");
    expect(session.state.tool).toBe("select");
  });

  it("键盘 Enter 确认放置，预览期间不把物件当作已确认", async () => {
    const view = container.querySelector(".pl-viewport")!;
    session.hover(vec(1, 0, 1));
    expect(session.state.plan.pieces.size).toBe(0);
    await key(view, "Enter");
    expect(session.state.plan.pieces.size).toBe(1);
  });

  it("卸载再挂载后计划和撤销记录仍在", async () => {
    await act(async () => {
      session.hover(vec(1, 0, 1));
      session.apply();
      root.unmount();
    });
    root = createRoot(container);
    await mount();
    expect(container.querySelector(".pl-status")?.textContent).toContain("1 个物件");
    await click("撤销");
    expect(session.state.plan.pieces.size).toBe(0);
  });

  it("弹出新建模态框前等待 beforeModal，关闭或卸载时释放封锁", async () => {
    const events: string[] = [];
    HTMLDialogElement.prototype.showModal = () => void events.push("showModal");
    let allow = false;
    const beforeModal = vi.fn(async () => {
      events.push("beforeModal");
      if (!allow) throw new Error("未确认松键");
      return () => void events.push("release");
    });
    await act(async () => root.render(<IslandEditor session={session} host={{ ...host, beforeModal }} />));
    await click("新建");
    expect(events).toEqual(["beforeModal"]);
    expect(container.querySelector(".pl-message")?.textContent).toContain("未确认松键");

    allow = true;
    await click("新建");
    expect(events).toEqual(["beforeModal", "beforeModal", "showModal"]);
    // 对话框打开期间不提前释放，关闭后才释放。
    await act(async () => {
      container.querySelector("dialog")!.dispatchEvent(new Event("close"));
    });
    expect(events).toEqual(["beforeModal", "beforeModal", "showModal", "release"]);

    // 打开期间卸载组件也必须释放封锁。
    await click("新建");
    expect(events).toEqual(["beforeModal", "beforeModal", "showModal", "release", "beforeModal", "showModal"]);
    await act(async () => root.unmount());
    expect(events).toEqual([
      "beforeModal",
      "beforeModal",
      "showModal",
      "release",
      "beforeModal",
      "showModal",
      "release",
    ]);
  });
});
