import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import mineFile from "../../../../crates/island_map/tests/data/mine.json?raw";
import presetFile from "../../../../crates/island_map/tests/data/base.json?raw";
import furniture from "../api/fixtures/furniture.json";
import {
  EMPTY,
  FURNITURE,
  type Reply,
  desktop,
  isolate,
  letter,
  openLetter,
  shipped,
  snapshot,
  start,
  ticket,
} from "../test/desktop";

isolate();

/** 有素材目录，还没有蓝图。 */
const CATALOG = snapshot({ ...furniture, blueprint: null }, null);
const loaded = (island: string | null, added: unknown = null) => ({ status: "loaded", island, added });
const empty = JSON.stringify({ ...JSON.parse(presetFile), layers: [{ id: "open-air", chunks: [] }] });
const SKETCH = "地形是示意的，不是你岛上的实际地形";

/** 信纸上「岛的地形」那一折。 */
const fold = () => screen.getByRole("heading", { name: "岛的地形" }).parentElement!;
const terrain = () => fold().querySelector("p")!.textContent;
/** 岛名旁边的说明：岛上铺着的是哪种地形。 */
const ground = () => document.querySelector(".pl-where")!.textContent;
const click = (name: string) => userEvent.click(screen.getByRole("button", { name }));
async function boot(replies: Record<string, Reply> = {}, on = CATALOG) {
  const backend = desktop(on, replies);
  await start();
  await waitFor(() => expect(document.querySelector(".pl-where")).not.toBeNull());
  await openLetter("plan");
  return backend;
}

describe("默认岛与自己的扫描数据", () => {
  it.each([
    ["有素材目录", CATALOG],
    ["还没有素材目录", EMPTY],
  ])("%s时打开默认岛，不再是示意小岛", async (_, on) => {
    shipped.load = async () => presetFile;
    await boot({}, on);
    expect(ground()).toContain("没有核实过你岛上是不是还这样");
    expect(ground()).not.toContain("示意");
    expect(terrain()).toBe("默认岛");
    expect(screen.queryByRole("button", { name: "清空扫描数据" })).toBeNull();
  });

  it.each([
    ["缺失", async () => null, /软件里缺少默认岛文件/],
    ["不是 JSON", async () => "{坏", /默认岛文件已损坏/],
    ["错拿成用户的岛", async () => mineFile, /默认岛文件已损坏/],
    ["读取出错", async () => Promise.reject(new Error("载入失败")), /默认岛文件已损坏/],
    ["还没有数据", async () => empty, /还没有带上默认岛的数据/],
  ])("默认岛%s时说明情况，改用示意小岛", async (_, load, text) => {
    shipped.load = load;
    await boot();
    expect(ground()).toContain(SKETCH);
    expect(fold().textContent).toMatch(text);
    expect(fold().textContent).toContain("示意小岛，不是真实地形");
  });

  it("默认岛坏了也不影响用户自己的数据", async () => {
    shipped.load = async () => "{坏";
    await boot({ read_my_island: () => loaded(mineFile) });
    expect(ground()).toContain("地形来自扫描");
    expect(terrain()).toBe("你的扫描数据");
    expect(fold().textContent).toContain("现在只显示你自己的扫描数据");
  });

  it.each([
    ["后端读不出", () => ({ status: "failed", failure: { fileName: "my-island.json", code: "my_island_invalid", detail: "x" } })],
    ["内容不对", () => loaded("{}")],
  ])("用户数据%s时自己翻出信纸说明原因，仍显示默认岛，并可以清空", async (_, reply) => {
    shipped.load = async () => presetFile;
    desktop(CATALOG, { read_my_island: reply });
    await start();
    await waitFor(() => expect(letter()).not.toBeNull());
    expect(screen.getByText("本机保存的扫描数据读不出来")).toBeTruthy();
    expect(terrain()).toBe("默认岛");
    expect(screen.getByRole("button", { name: "清空扫描数据" })).toBeTruthy();
  });

  it("读取命令没有执行成功时照常打开", async () => {
    await boot({
      read_my_island: () => {
        throw new Error("boom");
      },
    });
    expect(ground()).toContain(SKETCH);
    expect(screen.getByText("桌面后端没有响应")).toBeTruthy();
  });

  it("导入后盖在默认岛上，清空要再确认一次，之后回到默认岛", async () => {
    shipped.load = async () => presetFile;
    const added = { filled: 9, confirmed: 0, conflicts: 1, keptCorrections: 2 };
    const { names } = await boot({
      add_island_scan: () => loaded(mineFile, added),
      clear_my_island: () => loaded(null),
    });
    await click("导入扫描结果");
    expect(await screen.findByText(/新看清 9 格.*前后矛盾 1 格；2 格与你改正过的不符/)).toBeTruthy();
    expect(terrain()).toBe("默认岛，加上你的扫描数据");
    await click("清空扫描数据");
    expect(names()).not.toContain("clear_my_island");
    await click("返回");
    await click("清空扫描数据");
    await click("确定清空");
    await waitFor(() => expect(terrain()).toBe("默认岛"));
    expect(names().filter((name) => name === "clear_my_island")).toHaveLength(1);
  });

  it("导入不成时原来的都不变", async () => {
    shipped.load = async () => presetFile;
    const failure = { fileName: "总图.csv", code: "island_invalid", detail: "x" };
    const { names } = await boot({ add_island_scan: () => ({ status: "failed", failure }) });
    await click("导入扫描结果");
    expect(await screen.findByText("这不是能用的扫描结果")).toBeTruthy();
    expect(fold().textContent).toContain("你的扫描数据没有改动");
    expect(terrain()).toBe("默认岛");
    expect(names()).toEqual(["get_snapshot", "add_island_scan"]);
  });

  it("换地形前先问未保存的改动", async () => {
    const { names } = await boot({ add_island_scan: () => loaded(mineFile) }, FURNITURE);
    screen.getByRole("application").focus();
    await userEvent.keyboard("{Control>}a{/Control}{Delete}");
    await openLetter("plan");
    await click("导入扫描结果");
    expect(screen.getByRole("dialog", { name: "岛上有没保存的改动" })).toBeTruthy();
    await click("返回");
    expect(names()).not.toContain("add_island_scan");
    expect(ticket("plan").textContent).toContain("改动没保存");
  });

  it("新建规划用的是现在的岛", async () => {
    shipped.load = async () => presetFile;
    await boot({ close_blueprint: () => CATALOG }, FURNITURE);
    await click("新建");
    const form = await screen.findByRole("form", { name: "新建规划" });
    expect(form.textContent).not.toContain("示意小岛");
    await userEvent.click(form.querySelector<HTMLButtonElement>('[type="submit"]')!);
    await waitFor(() => expect(ground()).toContain("没有核实过你岛上是不是还这样"));
  });
});
