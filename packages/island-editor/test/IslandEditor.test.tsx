// @vitest-environment jsdom
import { act } from "react";
import { type Root, createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  type EditorHost,
  EditorSession,
  ISLAND_SIZE,
  IslandEditor,
  NewPlanForm,
  type Plan,
  demoIsland,
  vec,
} from "../src";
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
    expect(container.querySelector(".pl-status")?.textContent).toContain("改动没保存");
    host.saveBlueprint.mockResolvedValueOnce(true);
    await click("保存");
    expect(container.querySelector(".pl-status")?.textContent).not.toContain("改动没保存");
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
    expect(container.querySelector(".pl-note")?.textContent).toContain("范围 6×3×6");
    expect(button("石灯笼（普通款）").textContent).toContain("1×2×1");
    await act(async () => {
      session.choose("decor_stone_dup");
      session.hover(vec(1, 0, 1));
      session.apply();
      session.selectVisible();
    });
    expect(container.querySelector(".pl-selection")?.textContent).toContain("宽 1 高 2 深 1");
  });

  it("新建表单交出规划，会话本身不变；宿主拒绝时写出原因", async () => {
    const created: Plan[] = [];
    let refuse = false;
    const onCreate = (plan: Plan) => {
      if (refuse) throw new Error("先保存再新建");
      created.push(plan);
    };
    await act(async () =>
      root.render(<NewPlanForm session={session} onCreate={onCreate} onCancel={() => {}} />),
    );
    const { plan } = session.state;
    const form = container.querySelector("form")!;
    const submit = () => act(async () => form.requestSubmit());
    await submit();
    expect(created.at(-1)!.bounds.size).toEqual(ISLAND_SIZE);
    expect(created.at(-1)!.terrain).toBe(demoIsland());

    const blank = [...form.querySelectorAll("label")].find((l) => l.textContent!.includes("空白平台"))!;
    await act(async () => blank.click());
    await submit();
    expect(created.at(-1)!.bounds.size).toEqual(vec(24, 8, 24));
    expect(created.at(-1)!.terrain).not.toBe(demoIsland());
    expect(session.state.plan).toBe(plan);

    refuse = true;
    await submit();
    expect(created).toHaveLength(2);
    expect(form.querySelector('[role="alert"]')?.textContent).toBe("先保存再新建");
  });

  it("宿主自己提供文件操作时，没有这几个按钮", async () => {
    expect(["新建", "打开", "保存", "素材包"].every((name) => button(name))).toBe(true);
    await act(async () => root.render(<IslandEditor session={session} host={null} />));
    expect(["新建", "打开", "保存", "素材包"].some((name) => button(name))).toBe(false);
    expect(button("撤销")).toBeDefined();
  });

  it("缩成小图时整个编辑器不接受操作，放大后照旧", async () => {
    const show = (scale: number) =>
      act(async () => root.render(<IslandEditor session={session} host={host} scale={scale} />));
    const frame = container.querySelector(".pl-island-frame")!;
    await show(0.2);
    expect(frame.hasAttribute("inert")).toBe(true);
    await key(document.body, "x");
    expect(session.state.tool).toBe("place");
    await show(1);
    expect(frame.hasAttribute("inert")).toBe(false);
    await key(document.body, "x");
    expect(session.state.tool).toBe("erase");
  });

  // 反例：宿主正把键盘交给游戏主机，漏过来的 Delete 删掉了选中的物件，X 换了工具。
  it("宿主把键盘交给别处时快捷键都不响应，交回来照旧", async () => {
    const show = (shortcuts: boolean) =>
      act(async () => root.render(<IslandEditor session={session} host={host} shortcuts={shortcuts} />));
    await act(async () => {
      session.hover(vec(1, 0, 1));
      session.apply();
      session.select([...session.state.plan.pieces.keys()]);
    });
    const view = container.querySelector(".pl-viewport")!;
    await show(false);
    // 焦点在画面上，和焦点不在任何控件上，走的是两条路。
    for (const target of [view, document.body]) {
      await key(target, "Delete");
      expect(session.state.plan.pieces.size).toBe(1);
      await key(target, "x");
      expect(session.state.tool).toBe("place");
    }
    await key(view, "z", { ctrlKey: true });
    expect(session.state.plan.pieces.size).toBe(1);
    await show(true);
    await key(view, "Delete");
    expect(session.state.plan.pieces.size).toBe(0);
    await key(document.body, "x");
    expect(session.state.tool).toBe("erase");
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
    expect(container.querySelector(".pl-status")?.textContent).toContain("1 件");
    await click("撤销");
    expect(session.state.plan.pieces.size).toBe(0);
  });
});
