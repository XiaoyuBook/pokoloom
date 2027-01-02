// @vitest-environment jsdom
import { act } from "react";
import { type Root, createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import HOUSE from "../../../examples/blueprint_house_5x5x5.json?raw";
import MINE from "../../../examples/island_field_test_site.json?raw";
import PLACED from "../../../examples/placement_house_on_test_site.json?raw";
import { EditorSession, IslandEditor, type PlacementAnswer, type PlacingHost, readIslandMap } from "../src";
import sweep from "./fixtures/placement-sweep.json";
import { sampleCatalog } from "./helpers";

// jsdom 没有 WebGL：面板、键盘和导出不靠三维画面也要能用。

const land = readIslandMap(MINE);
/** `pokoloom-build fly-plan` 对示例落位打印的数（搭建 174 步、方块 87、134 秒、28%；拆除 121 步、154 秒、52%）。 */
const QUOTE = {
  build: { steps: 174, blocks: 87, seconds: 134, energy: 28 },
  demolish: { steps: 121, blocks: 87, seconds: 154, energy: 52 },
};
/** 施工规划对示例房子在这个位置怎么说，照 crates/auto_build 生成的那张表。 */
const verdictAt = (east: number, south: number): string =>
  sweep.rows[south - sweep.north]?.[east - sweep.west] ?? "s";
/** 照那张表答复的施工规划。 */
async function planner(placement: string): Promise<PlacementAnswer> {
  const { at } = JSON.parse(placement) as { at: { east: number; south: number } };
  const verdict = verdictAt(at.east, at.south);
  if (verdict === "o") return QUOTE;
  return { refused: verdict === "p" ? "没有找到飘浮可行的搭建顺序" : `放不下（${verdict}）` };
}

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
const status = () => panel()?.querySelector("[role=status]")?.textContent ?? null;
/** 建筑停下一会儿，编辑器去问施工规划，等答复回来。 */
const settle = () => act(async () => void (await new Promise((done) => setTimeout(done, 260))));
const move = async (east: number, south: number) => {
  await act(async () => session.moveBuilding(east, south));
  await settle();
};
const press = (key: string) =>
  act(async () => {
    const view = container.querySelector<HTMLElement>(".pl-viewport")!;
    const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
    view.dispatchEvent(event);
    return event.defaultPrevented;
  });

beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.spyOn(console, "error").mockImplementation(() => {});
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  session = EditorSession.field(sampleCatalog, land);
  host = {
    openBuilding: vi.fn(async () => ({ source: HOUSE, at: sweep.first_fit })),
    check: vi.fn(async () => null),
    quote: vi.fn(planner),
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
  it("选一张蓝图，停在规划选的位置；规划算得出计划才说可以放，确认后导出落位", async () => {
    expect(panel()).toBeNull();
    await click("整栋落位");
    expect(host.check).toHaveBeenCalledWith(HOUSE);
    expect(panel()!.textContent).toContain("5×5×5，87 块");
    // 初始位置是施工规划选的，不是编辑器自己挑的。
    expect(session.state.building).toMatchObject({ east: -11, south: 45 });
    // 还没问到之前不说可以放，也不能确认。
    expect(status()).toMatch(/正在问施工规划/);
    expect(button("确认落位")!.disabled).toBe(true);
    await settle();
    expect(status()).toBe("这里可以放：施工规划核对过，算得出计划。");

    await move(-11, 46);
    expect(panel()!.querySelector("[data-part=at]")!.textContent).toBe("最西最北一格：东 -11，南 46，地面高 4");
    expect(alerts()).toEqual([]);
    expect(host.quote).toHaveBeenLastCalledWith(PLACED);
    const rows = [...panel()!.querySelectorAll("tbody tr")].map((row) =>
      [...row.children].map((cell) => cell.textContent),
    );
    expect(rows).toEqual([
      ["搭建", "174 步", "87 块", "2 分 14 秒", "约 28%"],
      ["拆除", "121 步", "87 块", "2 分 34 秒", "约 52%"],
    ]);
    // 原始的秒数也看得到。
    expect(panel()!.querySelector("tbody td[title]")!.getAttribute("title")).toBe("134 秒");
    expect(panel()!.textContent).toContain("没有发送任何操作");
    // 没确认之前不能导出。
    expect(button("导出落位")!.disabled).toBe(true);

    await click("确认落位");
    expect(status()).toBe("已确认落位。");
    expect(panel()!.querySelectorAll("tbody tr")).toHaveLength(2);
    await click("导出落位");
    expect(host.savePlacement).toHaveBeenCalledExactlyOnceWith(PLACED);
    // 规划和蓝图都没动。
    expect(session.state.plan.pieces.size).toBe(0);
    expect(session.state.dirty).toBe(false);
  });

  it("必改 1：占地没问题、飘浮施工却够不到的地方，不说可以放，不能确认也不能导出", async () => {
    // 宿主没有给初始位置：编辑器先停在占地检查通过的第一处，正是评审的反例东 -10 南 44。
    host.openBuilding.mockResolvedValue({ source: HOUSE });
    await click("整栋落位");
    expect(session.state.building).toMatchObject({ east: -10, south: 44, check: { issues: [] } });
    await settle();
    expect(panel()!.dataset.verdict).toBe("refused");
    expect(alerts().join()).toMatch(/这里不能落位，施工规划搭不了：没有找到飘浮可行的搭建顺序/);
    expect(status()).toBeNull();
    expect(panel()!.textContent).not.toContain("可以放");
    expect(panel()!.querySelector("table")).toBeNull();
    expect(button("确认落位")!.disabled).toBe(true);
    expect(button("导出落位")!.disabled).toBe(true);
    // 键盘上按回车也确认不了，但这个键算用掉了。
    expect(await press("Enter")).toBe(true);
    expect(session.state.building!.confirmed).toBe(false);
    expect(host.savePlacement).not.toHaveBeenCalled();
  });

  it("必改 1：示例场地上每一处占地检查通过的位置，界面说可以放的恰好是规划能出计划的", async () => {
    await click("整栋落位");
    const shown: string[] = [];
    for (let r = 0; r < sweep.rows.length; r++) {
      for (let i = 0; i < sweep.rows[r]!.length; i++) {
        const [east, south] = [sweep.west + i, sweep.north + r];
        await act(async () => session.moveBuilding(east, south));
        if (session.state.building!.check.issues.length > 0) {
          // 占地有问题的不去问规划，当场就不能确认。
          expect(button("确认落位")!.disabled, `东 ${east} 南 ${south}`).toBe(true);
          expect(verdictAt(east, south), `东 ${east} 南 ${south}`).not.toMatch(/[op]/);
          continue;
        }
        await settle();
        const says = panel()!.textContent!.includes("这里可以放");
        const confirmable = !button("确认落位")!.disabled;
        expect([says, confirmable], `东 ${east} 南 ${south}`).toEqual(Array(2).fill(verdictAt(east, south) === "o"));
        shown.push(`${east},${south}:${says ? "可以放" : "不能放"}`);
      }
    }
    expect(shown).toEqual([
      "-12,44:不能放",
      "-11,44:不能放",
      "-10,44:不能放",
      "-12,45:可以放",
      "-11,45:可以放",
      "-12,46:可以放",
      "-11,46:可以放",
      "-14,48:不能放",
      "-14,49:可以放",
    ]);
  });

  it("占地有问题时写出原因，不问规划，不能确认；Esc 收起", async () => {
    await click("整栋落位");
    await settle();
    host.quote.mockClear();
    await move(-15, 46);
    expect(alerts().join()).toMatch(/这里不能落位.*有东西占着/);
    expect(panel()!.querySelectorAll("[data-issue]")).toHaveLength(2);
    expect(button("确认落位")!.disabled).toBe(true);
    expect(host.quote).not.toHaveBeenCalled();
    await press("Enter");
    expect(session.state.building!.confirmed).toBe(false);

    await move(-11, 46);
    await press("Enter");
    expect(session.state.building!.confirmed).toBe(true);
    await press("Escape");
    expect(panel()).toBeNull();
    expect(button("整栋落位")).toBeDefined();
  });

  it("挪动以后原来的答复和确认都作废，停下来再问一次；途中经过的位置不问", async () => {
    await click("整栋落位");
    await move(-11, 46);
    await click("确认落位");
    host.quote.mockClear();
    // 一口气挪过三格，只问停下的那一格。
    await act(async () => {
      session.moveBuilding(-12, 46);
      session.moveBuilding(-12, 45);
      session.moveBuilding(-11, 45);
    });
    expect(session.state.building).toMatchObject({ confirmed: false, verdict: { state: "unasked" } });
    expect(panel()!.querySelector("table")).toBeNull();
    expect(button("导出落位")!.disabled).toBe(true);
    await settle();
    expect(host.quote).toHaveBeenCalledTimes(1);
    expect(host.quote.mock.calls[0]![0]).toContain('"south": 45');
    expect(status()).toMatch(/这里可以放/);
  });

  it("迟到的答复不算到别的位置上", async () => {
    let answer!: (value: PlacementAnswer) => void;
    host.quote.mockImplementationOnce(() => new Promise((resolve) => (answer = resolve)));
    await click("整栋落位");
    await settle();
    expect(panel()!.dataset.verdict).toBe("asking");
    // 答复还没回来就挪到了够不到的地方。
    await move(-10, 44);
    await act(async () => answer(QUOTE));
    expect(panel()!.dataset.verdict).toBe("refused");
    expect(button("确认落位")!.disabled).toBe(true);
  });

  it("复审必改 1：折返回原处以后，第一次问的旧答复晚到，不能盖掉新的拒绝", async () => {
    let late!: (value: PlacementAnswer) => void;
    host.openBuilding.mockResolvedValue({ source: HOUSE, at: { east: -11, south: 46 } });
    host.quote
      // 第一次在东 -11 南 46 问，答复迟迟不回。
      .mockImplementationOnce(() => new Promise((resolve) => (late = resolve)))
      // 挪到东 -12 南 46，照常答复。
      .mockImplementationOnce(planner)
      // 挪回东 -11 南 46 再问：这期间岛数据变了，规划不肯了。
      .mockImplementationOnce(async () => ({ refused: "岛模型已经变了，这里现在放不下" }));
    await click("整栋落位");
    await settle();
    await move(-12, 46);
    await move(-11, 46);
    expect(host.quote).toHaveBeenCalledTimes(3);
    expect(panel()!.dataset.verdict).toBe("refused");
    // 旧答复这时才到。
    await act(async () => late(QUOTE));
    expect(panel()!.dataset.verdict).toBe("refused");
    expect(alerts().join()).toMatch(/岛模型已经变了/);
    expect(panel()!.textContent).not.toContain("这里可以放");
    expect(button("确认落位")!.disabled).toBe(true);
    expect(session.confirmBuilding()).toBe(false);
    expect(() => session.exportPlacement()).toThrow(/还没有确认/);
  });

  it("复审必改 1：折返后旧答复落在还没重问的那一会儿里，也不作数，照样重问", async () => {
    let late!: (value: PlacementAnswer) => void;
    host.openBuilding.mockResolvedValue({ source: HOUSE, at: { east: -11, south: 46 } });
    host.quote
      .mockImplementationOnce(() => new Promise((resolve) => (late = resolve)))
      .mockImplementationOnce(async () => ({ refused: "岛模型已经变了，这里现在放不下" }));
    await click("整栋落位");
    await settle();
    expect(panel()!.dataset.verdict).toBe("asking");
    // 挪开又挪回，还没停够时间、没有重问，旧答复就到了。
    await act(async () => {
      session.moveBuilding(-12, 46);
      session.moveBuilding(-11, 46);
    });
    await act(async () => late(QUOTE));
    expect(panel()!.dataset.verdict).toBe("unasked");
    expect(button("确认落位")!.disabled).toBe(true);
    expect(session.confirmBuilding()).toBe(false);
    // 停够了照样重问，以这一次为准。
    await settle();
    expect(host.quote).toHaveBeenCalledTimes(2);
    expect(panel()!.dataset.verdict).toBe("refused");
  });

  it("复审必改 1：岛数据换了以后，换之前问的答复不算到重新放的建筑上", async () => {
    let late!: (value: PlacementAnswer) => void;
    host.openBuilding.mockResolvedValue({ source: HOUSE, at: { east: -11, south: 46 } });
    host.quote.mockImplementationOnce(() => new Promise((resolve) => (late = resolve)));
    await click("整栋落位");
    await settle();
    // 岛数据换了一份：正在落位的收起。
    await act(async () => session.setLand(readIslandMap(MINE)));
    expect(panel()).toBeNull();
    host.quote.mockImplementation(async () => ({ refused: "新的岛数据上这里放不下" }));
    await click("整栋落位");
    expect(session.state.building).toMatchObject({ east: -11, south: 46 });
    await act(async () => late(QUOTE));
    expect(panel()!.dataset.verdict).not.toBe("ok");
    await settle();
    expect(panel()!.dataset.verdict).toBe("refused");
    expect(session.confirmBuilding()).toBe(false);
  });

  it("复审建议 1：落位时 Ctrl+Z 不会悄悄撤掉底下规划里的方块；选文件的按钮不能连点", async () => {
    const { plan } = session.state;
    const at = land.toEditor(-9, 52);
    plan.commit([], [{ placeableId: "blk_brick", at: { x: at.x, y: 4 + land.lift, z: at.z }, rotation: 0 }]);
    await act(async () => session.select([]));
    expect(session.state.plan.pieces.size).toBe(1);
    // 选文件的框还开着的时候再点，不会再开一个。
    let pick!: (value: { source: string }) => void;
    host.openBuilding.mockImplementationOnce(() => new Promise((resolve) => (pick = resolve)));
    await click("整栋落位");
    expect(button("整栋落位")!.disabled).toBe(true);
    await click("整栋落位");
    expect(host.openBuilding).toHaveBeenCalledTimes(1);
    await act(async () => pick({ source: HOUSE }));
    await settle();
    expect(panel()).not.toBeNull();

    for (const init of [{ ctrlKey: true }, { ctrlKey: true, shiftKey: true }, { metaKey: true }]) {
      await act(async () => {
        const view = container.querySelector<HTMLElement>(".pl-viewport")!;
        view.dispatchEvent(new KeyboardEvent("keydown", { key: "z", bubbles: true, cancelable: true, ...init }));
      });
      expect(session.state.plan.pieces.size).toBe(1);
    }
    await act(async () => {
      const view = container.querySelector<HTMLElement>(".pl-viewport")!;
      view.dispatchEvent(new KeyboardEvent("keydown", { key: "y", ctrlKey: true, bubbles: true, cancelable: true }));
    });
    expect(session.state.plan.pieces.size).toBe(1);
    expect(session.state.notice).toMatchObject({ tone: "error" });
    expect(session.state.notice!.text).toMatch(/整栋落位时不能撤销/);
    expect(session.state.building).not.toBeNull();
    // 收起以后照常撤销。
    await press("Escape");
    await act(async () => session.undo());
    expect(session.state.plan.pieces.size).toBe(0);
  });

  it("施工规划不收的蓝图，落位前就拒绝", async () => {
    host.check.mockResolvedValue("第 1 层分成了不相连的几块");
    await click("整栋落位");
    expect(session.state.building).toBeNull();
    expect(session.state.notice).toEqual({ tone: "error", text: "整栋落位失败：第 1 层分成了不相连的几块" });
    // 编辑器自己看得出来的超限，不必问施工规划也拒绝。
    host.check.mockResolvedValue(null);
    const wide = HOUSE.replace('"width_x": 5,\n      "height_y": 5', '"width_x": 129,\n      "height_y": 5');
    host.openBuilding.mockResolvedValue({ source: wide });
    await click("整栋落位");
    expect(session.state.building).toBeNull();
    expect(session.state.notice!.text).toMatch(/超出施工上限/);
    // 取消选文件，什么都不发生。
    host.openBuilding.mockResolvedValue(null);
    await act(async () => session.dismissNotice());
    await click("整栋落位");
    expect([session.state.building, session.state.notice]).toEqual([null, null]);
  });

  it("复审建议 3：没问到施工规划和规划说搭不了，写法不一样", async () => {
    host.quote.mockRejectedValue(new Error("本机保存的扫描数据读不出来"));
    await click("整栋落位");
    await settle();
    expect(panel()!.dataset.verdict).toBe("failed");
    expect(alerts()).toEqual(["没能问到施工规划，所以不能确认：本机保存的扫描数据读不出来"]);
    // 换位置帮不上忙，不提。
    expect(panel()!.textContent).not.toContain("换个位置");
    expect(button("确认落位")!.disabled).toBe(true);
    expect(session.confirmBuilding()).toBe(false);
    expect(session.state.notice!.text).toMatch(/没能问到施工规划/);
    // 规划说搭不了的才提示换位置。
    host.quote.mockImplementation(planner);
    await move(-10, 44);
    expect(panel()!.dataset.verdict).toBe("refused");
    expect(panel()!.textContent).toContain("换个位置试试");
  });

  it("自查：规划的答复看不懂时当作没问到，不当成能搭", async () => {
    await click("整栋落位");
    await settle();
    for (const odd of [
      {},
      { status: "failed" },
      { build: QUOTE.build },
      { build: QUOTE.build, demolish: { ...QUOTE.demolish, seconds: "很久" } },
      { build: null, demolish: null },
      null,
    ]) {
      await move(-12, 46);
      host.quote.mockResolvedValueOnce(odd as never);
      await move(-11, 46);
      expect(panel()!.dataset.verdict, JSON.stringify(odd)).toBe("failed");
      expect(button("确认落位")!.disabled).toBe(true);
      expect(session.confirmBuilding()).toBe(false);
    }
  });

  it("第四轮评审建议 1：选文件期间换了岛数据，照旧数据代选的位置和说明都不用", async () => {
    let answer!: (found: { source: string; at: { east: number; south: number }; hint: string }) => void;
    host.openBuilding.mockReturnValue(new Promise((done) => (answer = done)));
    await click("整栋落位");
    // 文件对话框还开着，岛数据换成了另一份。
    await act(async () => session.setLand(readIslandMap(MINE)));
    await act(async () => answer({ source: HOUSE, at: { east: -11, south: 45 }, hint: "照旧数据说的话" }));
    // 不停在照旧数据选的东 -11 南 45，编辑器照现在的数据自己找；旧的说明不显示。
    expect(session.state.building).toMatchObject({ east: -10, south: 44 });
    expect(session.state.notice).toBeNull();
  });

  it("第四轮评审必改 3：宿主答复了没有代选位置（at 为 null），编辑器不再自己找，停在眼前", async () => {
    host.openBuilding.mockResolvedValue({ source: HOUSE, at: null, hint: "没有代选位置，请自己拖" });
    await click("整栋落位");
    // 编辑器自己找的话会停在东 -10 南 44。
    const { east, south } = session.state.building!;
    expect([east, south]).not.toEqual([-10, 44]);
    expect(session.state.notice).toEqual({ tone: "info", text: "没有代选位置，请自己拖" });
  });

  it("宿主说没有代选位置时，把它的话告诉用户", async () => {
    host.openBuilding.mockResolvedValue({ source: HOUSE, hint: "这张蓝图较大，没有代选位置，请自己拖" });
    await click("整栋落位");
    expect(session.state.notice).toEqual({ tone: "info", text: "这张蓝图较大，没有代选位置，请自己拖" });
  });

  it("必改 1：没有施工规划可问的宿主只能拖动和看占地检查，确认不了，也导不出落位", async () => {
    const { openBuilding, savePlacement } = host;
    await mount({ openBuilding, savePlacement });
    await click("整栋落位");
    await move(-11, 46);
    expect(panel()!.dataset.verdict).toBe("none");
    expect(status()).toMatch(/这里没有施工规划可问，所以确认不了/);
    expect(panel()!.textContent).not.toContain("这里可以放");
    expect(button("确认落位")!.disabled).toBe(true);
    expect(button("导出落位")!.disabled).toBe(true);
    await press("Enter");
    expect(session.state.building!.confirmed).toBe(false);
    expect(session.state.notice!.text).toMatch(/没有施工规划可问/);
    expect(() => session.exportPlacement()).toThrow(/还没有确认/);
    expect(savePlacement).not.toHaveBeenCalled();
  });

  it("建议 4：落位时单块的快捷键不响应，不动规划也不弹提示", async () => {
    await click("整栋落位");
    await settle();
    const before = { ...session.state };
    for (const key of ["r", "c", "x", "g", "v", "b", "2", "Delete", "PageUp", "]"]) {
      expect(await press(key), key).toBe(false);
    }
    expect(session.state).toMatchObject({
      tool: before.tool,
      placeableId: before.placeableId,
      rotation: before.rotation,
      layer: before.layer,
      notice: null,
    });
    expect(session.state.building).toBe(before.building);
    expect(session.state.plan.pieces.size).toBe(0);
  });

  it("没有自己的岛数据，或者宿主不提供时，没有这个入口", async () => {
    await mount(null);
    expect(button("整栋落位")).toBeUndefined();
    session = EditorSession.island(sampleCatalog);
    await mount();
    expect(button("整栋落位")).toBeUndefined();
  });
});
