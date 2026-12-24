// @vitest-environment jsdom
import { act } from "react";
import { type Root, createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { type EditorHost, EditorSession, IslandEditor, vec } from "../src";
import { sampleCatalog } from "./helpers";

// jsdom 没有 WebGL，这里同时验证三维画面不可用时，规划仍能编辑和导出。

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
  it("三维画面不可用时说明原因，仍可导出", async () => {
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("无法显示三维画面");
    host.saveBlueprint.mockResolvedValueOnce(true);
    await click("导出");
    expect(host.saveBlueprint).toHaveBeenCalledWith(session.exportBlueprint());
  });

  it("导入失败时提示原因并保留计划，取消时没有变化", async () => {
    session.hover(vec(1, 0, 1));
    session.apply();
    const before = session.exportBlueprint();
    host.openBlueprint.mockResolvedValueOnce("{}");
    await click("导入");
    expect(container.querySelector(".pl-message")?.textContent).toContain("导入失败");
    expect(session.exportBlueprint()).toBe(before);
    await act(async () => session.dismissNotice());
    host.openBlueprint.mockResolvedValueOnce(null);
    await click("导入");
    expect(container.querySelector(".pl-message")).toBeNull();
  });

  it("取消保存不算已导出", async () => {
    await act(async () => {
      session.hover(vec(1, 0, 1));
      session.apply();
    });
    host.saveBlueprint.mockResolvedValueOnce(false);
    await click("导出");
    expect(container.querySelector(".pl-status")?.textContent).toContain("未导出");
    host.saveBlueprint.mockResolvedValueOnce(true);
    await click("导出");
    expect(container.querySelector(".pl-status")?.textContent).not.toContain("未导出");
  });

  it("旧导出完成后不清掉新编辑的脏标记", async () => {
    let finish!: (saved: boolean) => void;
    host.saveBlueprint.mockImplementationOnce(
      () => new Promise<boolean>((resolve) => (finish = resolve)),
    );
    await act(async () => {
      button("导出").click();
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
});
