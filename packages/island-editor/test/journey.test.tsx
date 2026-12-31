// @vitest-environment jsdom
import * as fc from "fast-check";
import { act } from "react";
import { type Root, createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { EditorSession, IslandEditor, Plan, SLOT_COUNT, type Vec3, vec } from "../src";
import { sampleCatalog } from "./helpers";

// jsdom 没有 WebGL，用一个只记录调用的替身代替三维画面，核对界面与会话之间的配合。
const view = vi.hoisted(() => ({
  setGreenery: vi.fn(),
  setQuality: vi.fn(),
  setPace: vi.fn(),
  watchQuality: vi.fn((listener: (tier: string) => void) => {
    listener("low");
    return () => {};
  }),
  setInsets: vi.fn(),
  setPack: vi.fn(),
  resetCamera: vi.fn(),
  topView: vi.fn(),
  focus: vi.fn(),
  zoom: vi.fn(),
  drive: vi.fn(),
  dispose: vi.fn(),
  hint: vi.fn(() => () => {}),
  pin: vi.fn((_: HTMLElement, __: Vec3) => () => {}),
  watchAzimuth: vi.fn(() => () => {}),
  surfaceAt: () => 6,
  screenAxes: () => ({ right: { x: 1, y: 0, z: 0 }, down: { x: 0, y: 0, z: 1 } }),
  portraits: { acquire: () => () => {}, peek: () => null },
}));
vi.mock("../src/render/IslandView", () => ({
  IslandView: function IslandView() {
    return view;
  },
}));

let session: EditorSession;
let container: HTMLElement;
let root: Root;
const text = () => container.textContent!;
const stage = () => container.querySelector<HTMLElement>(".pl-viewport")!;
const buttons = () => [...container.querySelectorAll("button")];
const nameOf = (b: HTMLElement) => b.getAttribute("aria-label") ?? b.textContent!;
const button = (name: string) => buttons().find((b) => nameOf(b).startsWith(name));
const click = (name: string) => act(async () => button(name)!.click());
const key = (value: string, init: KeyboardEventInit = {}, type = "keydown") =>
  act(async () => {
    const e = new KeyboardEvent(type, { key: value, bubbles: true, cancelable: true, ...init });
    (document.activeElement ?? stage()).dispatchEvent(e);
  });
const show = async (next: EditorSession) => {
  session = next;
  await act(async () => root.render(<IslandEditor session={session} />));
};
const placed = () => [...session.state.plan.pieces.values()].map((p) => p.at);

beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
  await show(EditorSession.island(sampleCatalog));
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

describe("从全岛到地块", () => {
  it("俯瞰时说明地形是示意的，点地名进入地块，返回后标出那里规划了多少", async () => {
    expect(container.querySelector(".pl-where")?.textContent).toContain("地形是示意的，不是你岛上的实际地形");
    expect(text()).toContain("点岛上任意一处");
    expect(container.querySelector(".pl-left")!.hasAttribute("inert")).toBe(true);
    expect(container.querySelector(".pl-hotbar")).toBeNull();

    await click("中央草地");
    expect(container.querySelector(".pl-where h2")?.textContent).toBe("中央草地");
    expect(container.querySelector(".pl-left")!.hasAttribute("inert")).toBe(false);
    expect(container.querySelectorAll(".pl-slot")).toHaveLength(SLOT_COUNT);
    expect(document.activeElement).toBe(stage());

    await act(async () => {
      session.choose("blk_brick");
      session.hover(vec(98, 6, 86));
      session.apply();
    });
    await click("全岛");
    expect(session.state.plot).toBeNull();
    expect(button("中央草地，规划了 1 个物件")).toBeDefined();
    expect(button("南沙滩")).toBeDefined();
  });

  it("只用键盘也能走完：进地块、挪光标、放下、撤销、返回", async () => {
    await click("中央草地");
    // 第一次按方向键，光标出现在地块中央。
    await key("ArrowRight");
    const start = session.state.cursor!;
    await key("ArrowRight");
    await key("ArrowDown");
    expect(session.state.cursor).toEqual(vec(start.x + 1, start.y, start.z + 1));
    await key("Enter");
    expect(placed()).toEqual([session.state.cursor]);
    await key("z", { ctrlKey: true });
    expect(placed()).toEqual([]);
    await key("3");
    expect(session.state.placeableId).toBe(session.state.slots[2]);
    await key("PageUp");
    expect(session.state).toMatchObject({ layer: 7, snap: "layer" });
    // 没有翻页键的键盘用方括号；F 聚焦；Z、C 不再升降镜头。
    await key("]");
    expect(session.state.layer).toBe(8);
    await key("[");
    await key("[");
    expect(session.state.layer).toBe(6);
    await key("]");
    await key("f");
    expect(view.focus).toHaveBeenCalledTimes(1);
    view.drive.mockClear();
    await key("z");
    await key("c");
    expect(view.drive).not.toHaveBeenCalled();
    await key("Escape");
    expect(session.state.plot).toBeNull();
    // 俯瞰时方向键移动镜头，数字键和回车都没有作用。
    await key("ArrowUp");
    expect(view.drive).toHaveBeenLastCalledWith("forward", true);
    await key("ArrowUp", {}, "keyup");
    expect(view.drive).toHaveBeenLastCalledWith("forward", false);
    await key("Enter");
    expect(placed()).toEqual([]);
  });

  it("建造时没有挪地块的箭头，镜头自己走", async () => {
    await click("中央草地");
    for (const side of ["东", "南", "西", "北"]) expect(button(`挪到${side}边`)).toBeUndefined();
  });

  it("放不下时在预览旁边写明原因，规划不变", async () => {
    await click("中央草地");
    await act(async () => {
      session.choose("blk_brick");
      session.hover(vec(98, 5, 86));
    });
    expect(container.querySelector(".pl-problem")?.textContent).toContain("与地形重叠");
    await key("Enter");
    expect(placed()).toEqual([]);
    expect(container.querySelector(".pl-message")?.textContent).toContain("与地形重叠");
    await act(async () => session.hover(vec(98, 6, 86)));
    expect(container.querySelector(".pl-problem")).toBeNull();
  });

  it("镜头速度可以选：默认标准，选了以后记住，下次打开还是它", async () => {
    const select = () => container.querySelector<HTMLSelectElement>('select[aria-label="镜头速度"]')!;
    const choose = (value: string) =>
      act(async () => {
        Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")!.set!.call(select(), value);
        select().dispatchEvent(new Event("change", { bubbles: true }));
      });
    expect(select().value).toBe("normal");
    expect([...select().options].map((o) => o.textContent)).toEqual(["很慢", "慢", "标准", "快"]);
    expect(view.setPace).toHaveBeenLastCalledWith(1);

    await choose("slow");
    expect(view.setPace).toHaveBeenLastCalledWith(0.55);
    await act(async () => root.unmount());
    root = createRoot(container);
    await show(EditorSession.island(sampleCatalog));
    expect(select().value).toBe("slow");
    expect(view.setPace).toHaveBeenLastCalledWith(0.55);

    await choose("normal");
    expect(view.setPace).toHaveBeenLastCalledWith(1);
    expect(localStorage.getItem("pokoloom.island.pace")).toBeNull();
  });

  it("画质可以选：默认自动并写出现在用的是哪一档，选了以后记住，下次打开还是它", async () => {
    const select = () => container.querySelector<HTMLSelectElement>('select[aria-label="画质"]')!;
    const choose = (value: string) =>
      act(async () => {
        // React 自己接管了 value，要用原生的设置方法它才认。
        Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")!.set!.call(select(), value);
        select().dispatchEvent(new Event("change", { bubbles: true }));
      });
    expect(select().value).toBe("auto");
    expect([...select().options].map((o) => o.textContent)).toEqual(["自动 · 低", "极高", "高", "中", "低", "最低"]);
    expect(view.setQuality).toHaveBeenLastCalledWith("auto");

    await choose("high");
    expect(select().value).toBe("high");
    expect(view.setQuality).toHaveBeenLastCalledWith("high");
    // 固定在一档时，自动那一项不再写现在用的是哪一档。
    expect(select().options[0]!.textContent).toBe("自动");

    // 关掉再打开，还是上次选的。
    await act(async () => root.unmount());
    root = createRoot(container);
    await show(EditorSession.island(sampleCatalog));
    expect(select().value).toBe("high");
    expect(view.setQuality).toHaveBeenLastCalledWith("high");

    // 选回自动就不再记着。
    await choose("auto");
    expect(view.setQuality).toHaveBeenLastCalledWith("auto");
    expect(localStorage.getItem("pokoloom.island.quality")).toBeNull();
  });

  it("草木可以隐藏，空白平台没有这个开关，也没有全岛可回", async () => {
    expect(view.setGreenery).toHaveBeenLastCalledWith(true);
    const pressed = () => button("草木")?.getAttribute("aria-pressed");
    expect(pressed()).toBe("true");
    await click("草木");
    expect(view.setGreenery).toHaveBeenLastCalledWith(false);
    expect(pressed()).toBe("false");

    await show(EditorSession.empty(sampleCatalog, vec(24, 8, 24)));
    expect(button("草木")).toBeUndefined();
    expect(button("全岛")).toBeUndefined();
    expect(container.querySelector(".pl-where h2")?.textContent).toBe("空白平台");
    expect(container.querySelectorAll(".pl-slot")).toHaveLength(SLOT_COUNT);
  });

  it("新建默认在示意小岛上，也可以选空白平台，换掉的规划能撤销找回", async () => {
    const before = session.state.plan;
    const form = container.querySelector("dialog form")!;
    const submit = () =>
      act(async () => {
        form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      });
    await submit();
    expect(session.state.plan).not.toBe(before);
    expect(session.state.plan.terrain.name).toBe("示意小岛");
    expect(session.state.plot).toBeNull();
    const blank = [...form.querySelectorAll("label")].find((l) => l.textContent!.includes("空白平台"))!;
    await act(async () => blank.click());
    await submit();
    expect(session.state.plan.bounds.size).toEqual(vec(24, 8, 24));
    expect(session.state.plot).toMatchObject({ width: 24, depth: 24 });
    await click("撤销");
    await click("撤销");
    expect(session.state.plan).toBe(before);
  });

  it("现场核对接入后，图例区分计划、现场已确认占用和未知", async () => {
    expect(container.querySelector(".pl-status")?.textContent).toContain("画面里的都是计划，未接入现场核对");
    await act(async () =>
      session.setSite({ confirmed: [{ min: vec(0, 0, 0), size: vec(1, 1, 1) }], empty: [] }),
    );
    const legend = container.querySelector(".pl-legend")!.textContent!;
    for (const word of ["计划", "现场已确认占用", "未知"]) expect(legend).toContain(word);
  });

  it("很大的平台没有地名，说明地面是空白的", async () => {
    const wide = { min: vec(0, 0, 0), size: vec(90, 8, 60) };
    await show(new EditorSession(new Plan(sampleCatalog, wide)));
    expect(container.querySelector(".pl-where")?.textContent).toContain("地面是空白的，不代表实际地形");
    expect(container.querySelectorAll(".pl-place")).toHaveLength(0);
    await act(async () => session.enterPlot(45, 30));
    expect(button("全岛")).toBeDefined();
  });
});

describe("快捷键", () => {
  /** 浏览器会把焦点从停用或不可操作的按钮上收走，jsdom 不会。 */
  const settle = () => {
    const held = document.activeElement as HTMLElement;
    if (held.matches(":disabled") || held.closest("[inert]")) held.blur();
  };

  it("不管刚才点了哪个按钮，按了什么键，快捷键都还有用", async () => {
    // 这几个会打开系统的窗口。
    const opensWindow = /^(新建|打开|保存|素材包)$/;
    const keys = fc.constantFrom("Escape", "Delete", "Enter", "ArrowRight", "x", "v", "PageUp");
    const press = async (step: number | string) => {
      if (typeof step === "string") return key(step);
      const usable = buttons().filter(
        (b) => !b.disabled && !b.closest("[inert], [hidden], dialog") && !opensWindow.test(nameOf(b)),
      );
      const b = usable[step % usable.length]!;
      b.focus();
      await act(async () => b.click());
    };
    await fc.assert(
      fc.asyncProperty(fc.array(fc.oneof(fc.nat(), keys), { minLength: 1, maxLength: 12 }), async (steps) => {
        await show(EditorSession.island(sampleCatalog));
        for (const step of steps) {
          await press(step);
          settle();
          view.topView.mockClear();
          await key("t");
          expect(view.topView).toHaveBeenCalledTimes(1);
        }
      }),
      { numRuns: 40 },
    );
  });

  it("在快捷栏上按 Esc、滚轮缩小之后，方向键仍归画面管", async () => {
    const leave: Record<string, () => Promise<void>> = {
      "在快捷栏上按 Esc": async () => {
        container.querySelectorAll<HTMLElement>(".pl-slot")[1]!.focus();
        await key("Escape");
      },
      滚轮缩小: async () => {
        container.querySelectorAll<HTMLElement>(".pl-slot")[1]!.focus();
        await act(async () => session.leavePlot());
      },
    };
    for (const go of Object.values(leave)) {
      await show(EditorSession.island(sampleCatalog));
      await click("中央草地");
      await go();
      settle();
      const before = session.state.cursor;
      view.drive.mockClear();
      await key("ArrowUp");
      expect(view.drive.mock.calls.length > 0 || session.state.cursor !== before).toBe(true);
    }
  });

  it("点过面板的空白处以后，方向键和回车照常放置", async () => {
    await click("中央草地");
    (document.activeElement as HTMLElement).blur();
    await key("ArrowRight");
    await key("Enter");
    expect(placed()).toEqual([session.state.cursor]);
  });

  it("编辑器被外层锁住、有对话框开着，或者焦点在别处时，按键不起作用", async () => {
    await click("中央草地");
    await key("x");
    expect(session.state.tool).toBe("erase");
    (document.activeElement as HTMLElement).blur();
    const outside = document.body.appendChild(document.createElement("input"));
    const dialog = container.querySelector("dialog")!;
    const states: [on: () => void, off: () => void][] = [
      [() => container.setAttribute("inert", ""), () => container.removeAttribute("inert")],
      [() => dialog.setAttribute("open", ""), () => dialog.removeAttribute("open")],
      [() => outside.focus(), () => outside.blur()],
    ];
    for (const [on, off] of states) {
      on();
      await key("b");
      expect(session.state.tool).toBe("erase");
      off();
      await key("b");
      expect(session.state.tool).toBe("place");
      await key("x");
    }
    outside.remove();
  });

  it("按住方向键时焦点去了别处，松开后镜头照样停下", async () => {
    stage().focus();
    await key("w");
    expect(view.drive).toHaveBeenLastCalledWith("forward", true);
    const outside = document.body.appendChild(document.createElement("input"));
    outside.focus();
    await key("w", {}, "keyup");
    expect(view.drive).toHaveBeenLastCalledWith("forward", false);
    outside.remove();
  });
});
