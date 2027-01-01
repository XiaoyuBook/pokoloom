// @vitest-environment jsdom
import { act } from "react";
import { type Root, createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import HOUSE from "../../../examples/blueprint_house_5x5x5.json?raw";
import MINE from "../../../examples/island_field_test_site.json?raw";
import PLACED from "../../../examples/placement_house_on_test_site.json?raw";
import { EditorSession, IslandEditor, type PlacingHost, readIslandMap } from "../src";
import { sampleCatalog } from "./helpers";

// jsdom 没有 WebGL：面板、键盘和导出不靠三维画面也要能用。

const land = readIslandMap(MINE);
/** `pokoloom-build fly-plan` 对示例落位打印的数（搭建 49 步、方块 87、60 秒、13%；拆除 121 步、154 秒、52%）。 */
const QUOTE = {
  build: { steps: 49, blocks: 87, seconds: 60, energy: 13 },
  demolish: { steps: 121, blocks: 87, seconds: 154, energy: 52 },
};

let session: EditorSession;
let container: HTMLElement;
let root: Root;
let host: { [K in keyof PlacingHost]-?: ReturnType<typeof vi.fn<NonNullable<PlacingHost[K]>>> };

const mount = (placing: PlacingHost | null = host) =>
  act(async () => root.render(<IslandEditor session={session} host={null} placing={placing} />));
const button = (name: string) =>
  [...container.querySelectorAll("button")].find((b) => b.textContent?.trim() === name);
const click = (name: string) => act(async () => button(name)!.click());
const panel = () => container.querySelector<HTMLElement>("section.pl-placing");
const alerts = () => [...(panel()?.querySelectorAll("[role=alert]") ?? [])].map((a) => a.textContent);
const move = (east: number, south: number) => act(async () => session.moveBuilding(east, south));

beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.spyOn(console, "error").mockImplementation(() => {});
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  session = EditorSession.field(sampleCatalog, land);
  host = {
    openBuilding: vi.fn(async () => HOUSE),
    check: vi.fn(async () => null),
    quote: vi.fn(async () => QUOTE),
    savePlacement: vi.fn(async () => true),
  };
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
  await mount();
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

describe("整栋落位的面板", () => {
  it("选一张蓝图，放好并确认，就显示步骤数、方块数、预计用时和能量，再导出落位", async () => {
    expect(panel()).toBeNull();
    await click("整栋落位");
    expect(host.check).toHaveBeenCalledWith(HOUSE);
    expect(panel()!.textContent).toContain("5×5×5，87 块");
    await move(-11, 46);
    expect(panel()!.querySelector("[data-part=at]")!.textContent).toBe("最西最北一格：东 -11，南 46，地面高 4");
    expect(alerts()).toEqual([]);
    // 没确认之前不问施工计划，也不能导出。
    expect(host.quote).not.toHaveBeenCalled();
    expect(button("导出落位")!.disabled).toBe(true);

    await click("确认落位");
    expect(host.quote).toHaveBeenCalledExactlyOnceWith(PLACED);
    const rows = [...panel()!.querySelectorAll("tbody tr")].map((row) =>
      [...row.children].map((cell) => cell.textContent),
    );
    expect(rows).toEqual([
      ["搭建", "49 步", "87 块", "1 分 0 秒", "约 13%"],
      ["拆除", "121 步", "87 块", "2 分 34 秒", "约 52%"],
    ]);
    // 原始的秒数也看得到。
    expect(panel()!.querySelector("tbody td[title]")!.getAttribute("title")).toBe("60 秒");
    expect(panel()!.textContent).toContain("没有发送任何操作");

    await click("导出落位");
    expect(host.savePlacement).toHaveBeenCalledExactlyOnceWith(PLACED);
    // 规划和蓝图都没动。
    expect(session.state.plan.pieces.size).toBe(0);
    expect(session.state.dirty).toBe(false);
  });

  it("占地有问题时写出原因，不能确认；挪到好地方再确认，旧的计划作废重算", async () => {
    await click("整栋落位");
    await move(-15, 46);
    expect(alerts().join()).toMatch(/这里不能落位.*有东西占着/);
    expect(panel()!.querySelectorAll("[data-issue]")).toHaveLength(2);
    expect(button("确认落位")!.disabled).toBe(true);
    // 键盘上按回车也确认不了。
    const view = container.querySelector<HTMLElement>(".pl-viewport")!;
    await act(async () => {
      view.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    expect(session.state.building!.confirmed).toBe(false);
    expect(host.quote).not.toHaveBeenCalled();

    await move(-11, 46);
    await act(async () => {
      view.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    expect(session.state.building!.confirmed).toBe(true);
    expect(panel()!.querySelectorAll("tbody tr")).toHaveLength(2);
    // Esc 收起正在落位的建筑，入口按钮回来。
    await act(async () => {
      view.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(panel()).toBeNull();
    expect(button("整栋落位")).toBeDefined();
  });

  it("挪动以后原来的施工计划不再显示", async () => {
    await click("整栋落位");
    await move(-11, 46);
    await click("确认落位");
    expect(panel()!.querySelector("table")).not.toBeNull();
    await move(-12, 46);
    expect(panel()!.querySelector("table")).toBeNull();
    expect(button("导出落位")!.disabled).toBe(true);
    await click("确认落位");
    expect(host.quote).toHaveBeenCalledTimes(2);
    expect(host.quote.mock.calls[1]![0]).toContain('"east": -12');
  });

  it("施工规划不收的蓝图，落位前就拒绝", async () => {
    host.check.mockResolvedValue("第 1 层分成了不相连的几块");
    await click("整栋落位");
    expect(session.state.building).toBeNull();
    expect(session.state.notice).toEqual({ tone: "error", text: "整栋落位失败：第 1 层分成了不相连的几块" });
    // 编辑器自己看得出来的超限，不必问施工规划也拒绝。
    host.check.mockResolvedValue(null);
    host.openBuilding.mockResolvedValue(HOUSE.replace('"width_x": 5,\n      "height_y": 5', '"width_x": 129,\n      "height_y": 5'));
    await click("整栋落位");
    expect(session.state.building).toBeNull();
    expect(session.state.notice!.text).toMatch(/超出施工上限/);
    // 取消选文件，什么都不发生。
    host.openBuilding.mockResolvedValue(null);
    await act(async () => session.dismissNotice());
    await click("整栋落位");
    expect([session.state.building, session.state.notice]).toEqual([null, null]);
  });

  it("施工规划不接受确认过的落位时写出它的原因，不能导出", async () => {
    host.quote.mockResolvedValue({ refused: "场地 (3,3) 前后矛盾，先裁定再导出" });
    await click("整栋落位");
    await move(-11, 46);
    await click("确认落位");
    expect(alerts()).toEqual(["施工规划不接受这个落位：场地 (3,3) 前后矛盾，先裁定再导出"]);
    expect(panel()!.querySelector("table")).toBeNull();
    expect(button("导出落位")!.disabled).toBe(true);
    // 问不到也一样。
    host.quote.mockRejectedValue(new Error("连不上"));
    await move(-12, 46);
    await click("确认落位");
    expect(alerts()).toEqual(["施工规划不接受这个落位：连不上"]);
  });

  it("没有施工规划可问的宿主：照样拖动、检查和导出，并说明计划要到桌面软件里算", async () => {
    const { openBuilding, savePlacement } = host;
    await mount({ openBuilding, savePlacement });
    await click("整栋落位");
    await move(-11, 46);
    await click("确认落位");
    expect(panel()!.textContent).toContain("施工计划要在桌面软件里算");
    await click("导出落位");
    expect(savePlacement).toHaveBeenCalledExactlyOnceWith(PLACED);
  });

  it("没有自己的岛数据，或者宿主不提供时，没有这个入口", async () => {
    await mount(null);
    expect(button("整栋落位")).toBeUndefined();
    session = EditorSession.island(sampleCatalog);
    await mount();
    expect(button("整栋落位")).toBeUndefined();
  });
});
