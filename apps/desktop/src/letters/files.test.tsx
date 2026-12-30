import { EditorSession } from "@pokoloom/island-editor/core";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import groundFile from "../../../../examples/blueprint_m1_ground_10x10.json";
import furnitureFile from "../../../../examples/blueprint_rotating_furniture.json";
import catalogFile from "../../../../tools/catalog/samples/catalog.sample.json";
import type { BlueprintView, Part, PartKind, Restored, Snapshot } from "../api";
// 由 Rust 测试生成，见 src-tauri/tests/workspace.rs 与 src-tauri/tests/pad.rs。
import broken from "../api/fixtures/broken-blueprint.json";
import furniture from "../api/fixtures/furniture.json";
import ground from "../api/fixtures/ground.json";
import mismatched from "../api/fixtures/mismatched-blueprint.json";
import padViews from "../api/fixtures/pad.json";
import unchecked from "../api/fixtures/unchecked.json";
import {
  EMPTY,
  FURNITURE,
  GROUND,
  type Reply,
  closeLetter,
  desktop,
  isolate,
  launch,
  letter,
  openLetter,
  openSheet,
  snapshot,
  start,
  swap,
  ticket,
  withPlan,
} from "../test/desktop";

isolate();

/** 有素材目录，还没有蓝图。 */
const CATALOG = snapshot({ ...furniture, blueprint: null }, null);
/** 蓝图还在，目录不在了。 */
function orphan(patch: Partial<BlueprintView> = {}): Snapshot {
  const { workspace, editor } = snapshot({ ...unchecked, blueprint: { ...unchecked.blueprint, ...patch } }, groundFile);
  return { workspace, editor: { ...editor, catalog: null } };
}
const ORPHAN = orphan();
/** 有问题的蓝图：界面上能看，编辑器不收。 */
function refused(blueprint: unknown, change: (file: typeof furnitureFile) => void): Snapshot {
  const file = structuredClone(furnitureFile);
  change(file);
  return snapshot({ ...furniture, blueprint }, file);
}
const useOtherCatalog = (file: typeof furnitureFile) => void (file.catalog_ref.catalog_version = "2.0.0");
const BLOCKED = refused(mismatched, useOtherCatalog);
const BROKEN = refused(broken, (file) => void (file.entities[2]!.placeable_id = "not_in_catalog"));

/** 开着的那张信纸。岛上的编辑器也有查找框和同名的按钮，要分开找。 */
const paper = () => within(letter()!);
const button = (name: string | RegExp) => paper().getByRole<HTMLButtonElement>("button", { name });
const press = (name: string | RegExp) => userEvent.click(button(name));
/** 蓝图票签右上角的圈：不用抽出信纸，也能打开文件或保存。 */
const ring = () =>
  within(ticket("plan").parentElement!).getByRole<HTMLButtonElement>("button", { name: /^(打开|保存)/ });

const opened = (next: Snapshot) => ({ status: "opened", snapshot: next });
const failed = (fileName: string, code: string) => ({ status: "failed", failure: { fileName, code, detail: "" } });
const CANCELLED = { status: "cancelled" };
const BAD_FILE = failed("坏文件.json", "invalid_json");
const restored = (patch: Partial<Restored>): Restored => ({
  catalog: false,
  blueprint: false,
  pack: null,
  problems: [],
  ...patch,
});
const crash = () => {
  throw new Error("内部错误");
};
/** 启动时后端还空着，随后才恢复出这份内容。 */
function restoring(next: Snapshot): Record<string, Reply> {
  let now = EMPTY;
  return {
    get_snapshot: () => now,
    restore_recent: () => {
      now = next;
      return restored({ catalog: true, blueprint: true });
    },
  };
}

/** 还没有结果的后端调用，由测试决定何时完成。 */
function pending() {
  let finish!: (value: unknown) => void;
  const result = new Promise((resolve) => {
    finish = resolve;
  });
  return { reply: () => result, finish: (value: unknown) => act(async () => finish(value)) };
}
/** 要证明的是「没有变化」时，没有东西可等，只能给晚到的结果一点时间。 */
const settle = () => act(() => new Promise<void>((done) => setTimeout(done, 30)));
/** 打开软件，上次的内容还没有读完。 */
async function launchEarly() {
  launch();
  await waitFor(() => expect(ring().disabled).toBe(false));
}
/** 删掉岛上的全部长椅，留下没保存的改动。 */
function edit() {
  const island = document.querySelector(".pl-island")!;
  fireEvent.keyDown(island, { key: "a", ctrlKey: true });
  fireEvent.keyDown(island, { key: "Delete" });
  expect(ticket("plan").textContent).toMatch(/^0件.*改动没保存$/);
}
/** 在信纸上打开新建规划的表单。 */
async function askForNew(): Promise<HTMLElement> {
  await openLetter("plan");
  await press("新建");
  return paper().findByRole("form", { name: "新建规划" });
}
const submit = (form: HTMLElement) => userEvent.click(within(form).getByRole("button", { name: "新建" }));

describe("打开文件", () => {
  it("浏览器里不能打开文件，原因说一次就够", async () => {
    launch();
    expect(ring().disabled).toBe(true);
    await openLetter("plan");
    for (const name of ["打开素材目录", "打开蓝图", "选择素材包文件夹"]) expect(button(name).disabled).toBe(true);
    expect(paper().getAllByText(/需要桌面软件/)).toHaveLength(1);
  });

  it("成功后显示材料数量和校验结论", async () => {
    const { names } = desktop(EMPTY, { open_blueprint: () => opened(GROUND) });
    await start();
    await openLetter("plan");
    await press("打开蓝图");
    expect(await paper().findByText("没有发现错误")).toBeTruthy();
    expect(names().at(-1)).toBe("open_blueprint");
    await openSheet("drawing");
    expect(paper().getByText("没有发现错误")).toBeTruthy();
    expect(paper().getByText(/不能用于实机施工/)).toBeTruthy();
    expect(paper().getByRole("row", { name: /blk_brick 100$/ })).toBeTruthy();
  });

  it("失败时说明原因，并保留原来的内容", async () => {
    desktop(FURNITURE, { open_blueprint: () => BAD_FILE });
    await start();
    await openLetter("plan");
    await press("换一份蓝图");
    expect(await paper().findByText("不是有效的 JSON 文件")).toBeTruthy();
    expect(paper().getByText("坏文件.json")).toBeTruthy();
    expect(paper().getByText(/仍显示/).textContent).toContain(furniture.blueprint.fileName);
    expect(ticket("plan").textContent).toMatch(/^4件/);
    await openSheet("drawing");
    expect(paper().getByRole("heading", { level: 2, name: furniture.blueprint.fileName })).toBeTruthy();
    expect(paper().getByRole("heading", { name: "材料数量" })).toBeTruthy();
    expect(paper().getByRole("row", { name: /furn_bench_2x1x1 4$/ })).toBeTruthy();
  });

  it("取消时保留内容，后端出错后可以重试", async () => {
    let boom = false;
    desktop(FURNITURE, { open_catalog: () => (boom ? crash() : CANCELLED) });
    await start();
    await openLetter("plan");
    const change = button("换一份素材目录");
    await userEvent.click(change);
    expect((await paper().findByText(/没有选择文件/)).textContent).toContain(furniture.catalog.fileName);
    boom = true;
    await userEvent.click(change);
    expect(await paper().findByText("桌面后端没有响应")).toBeTruthy();
    expect(change.disabled).toBe(false);
    await openSheet("catalog");
    expect(paper().getByRole("region", { name: "素材条目" })).toBeTruthy();
  });

  it("重试成功后，上次失败的说明不再留着", async () => {
    let outcome: unknown = BAD_FILE;
    desktop(FURNITURE, { open_blueprint: () => outcome });
    await start();
    await openLetter("plan");
    await press("换一份蓝图");
    expect(await paper().findByText("不是有效的 JSON 文件")).toBeTruthy();
    outcome = opened(GROUND);
    await press("换一份蓝图");
    await waitFor(() => expect(ticket("plan").textContent).toMatch(/^100件/));
    expect(paper().queryByText("不是有效的 JSON 文件")).toBeNull();
    expect(paper().queryByText(/仍显示/)).toBeNull();
  });

  it("换了一份蓝图以后，不再提上一份没有新建成", async () => {
    desktop(FURNITURE, { close_blueprint: crash, open_blueprint: () => opened(GROUND) });
    await start();
    const form = await askForNew();
    await submit(form);
    expect(await paper().findByText(/没有新建/)).toBeTruthy();
    await press("取消");
    await press("换一份蓝图");
    await waitFor(() => expect(ticket("plan").textContent).toMatch(/^100件/));
    expect(paper().queryByText(/没有新建/)).toBeNull();
  });

  it("没能恢复上次的内容：只打开蓝图时仍写明，打开了素材目录才不再提", async () => {
    desktop(EMPTY, { restore_recent: crash, open_blueprint: () => opened(ORPHAN), open_catalog: () => opened(FURNITURE) });
    await start();
    expect(await screen.findByText(/没有恢复上次打开的内容/)).toBeTruthy();
    await press("打开蓝图");
    await waitFor(() => expect(ticket("plan").textContent).toContain("还缺素材目录"));
    expect(paper().getByText(/没有恢复上次打开的内容/)).toBeTruthy();
    await press("打开素材目录");
    await waitFor(() => expect(ticket("plan").textContent).not.toContain("还缺素材目录"));
    expect(paper().queryByText(/没有恢复上次打开的内容/)).toBeNull();
  });

  it.each<[string, () => unknown, string]>([
    ["文件有问题", () => ({ status: "failed", failure: { fileName: "坏.json", code: "invalid_json", detail: "第 3 行" } }), "invalid_json：第 3 行"],
    ["后端没有响应", crash, "Error: 内部错误"],
  ])("没有打开时，技术信息里写着具体的原因，反馈时能抄下来：%s", async (_, reply, detail) => {
    desktop(FURNITURE, { open_blueprint: reply });
    await start();
    await openLetter("plan");
    await press("换一份蓝图");
    const summary = await paper().findByText("技术信息");
    expect(summary.closest("details")!.querySelector("code")!.textContent).toBe(detail);
  });

  it("正在选文件或保存时，信纸上写明在做什么，新建、保存和打开都不能点", async () => {
    const [choosing, packing, saving] = [pending(), pending(), pending()];
    desktop(FURNITURE, { open_catalog: choosing.reply, open_asset_pack: packing.reply, save_blueprint: saving.reply });
    await start();
    await openLetter("plan");
    const cover = () => within(letter()!.querySelector("header")!).getByRole("status").textContent;
    const stopped = () => paper().getAllByRole<HTMLButtonElement>("button").filter((one) => one.disabled).map((one) => one.textContent);
    expect([cover(), ...stopped()]).toEqual(["已保存"]);
    await press("换一份素材目录");
    expect([cover(), ...stopped()]).toEqual(["已保存", "保存", "新建", "换一份蓝图", "正在打开…", "导入扫描结果", "选择素材包文件夹"]);
    await choosing.finish(CANCELLED);
    await press("选择素材包文件夹");
    expect([cover(), ...stopped()]).toEqual(["已保存", "保存", "新建", "换一份蓝图", "换一份素材目录", "导入扫描结果", "正在打开…"]);
    await packing.finish(null);
    edit();
    await press("保存");
    expect([cover(), ...stopped()]).toEqual(["正在保存…", "正在保存…", "新建", "正在保存…", "正在保存…", "导入扫描结果", "选择素材包文件夹"]);
    await saving.finish(CANCELLED);
    expect([cover(), ...stopped()]).toEqual(["有未保存的改动"]);
  });

  it("对话框打开期间不能再开一个", async () => {
    const dialog = pending();
    const { names } = desktop(EMPTY, { open_blueprint: dialog.reply });
    await start();
    await openLetter("plan");
    // 票签、信纸和岛上的物件列表里各有一个。
    const others = [
      ...screen.getAllByRole<HTMLButtonElement>("button", { name: "打开素材目录" }),
      button("选择素材包文件夹"),
    ];
    expect(others).toHaveLength(4);
    // 按钮还没来得及停用时，紧接着又点了一下。
    fireEvent.click(button("打开蓝图"));
    fireEvent.click(others[0]!);
    await waitFor(() => expect(others.every((one) => one.disabled)).toBe(true));
    for (const one of others) await userEvent.click(one);
    expect(names()).toEqual(["get_snapshot", "open_blueprint"]);
    // 那几下什么都没发生，不能说成没有选择文件。
    expect(paper().queryByText(/没有选择/)).toBeNull();
    await dialog.finish(CANCELLED);
    await waitFor(() => expect(others.every((one) => !one.disabled)).toBe(true));
  });
});

describe("出了问题，写着原因的信纸自己翻出来", () => {
  it.each([
    ["素材目录", EMPTY, "open_catalog"],
    ["蓝图", CATALOG, "open_blueprint"],
  ])("从票签上打开%s没有成功时翻出来，取消选择不会", async (what, before, command) => {
    let outcome: unknown = CANCELLED;
    const { names } = desktop(before, { [command]: () => outcome });
    await start();
    let times = 0;
    const choose = async (next: unknown) => {
      outcome = next;
      expect(ring().textContent).toBe(`打开${what}`);
      await userEvent.click(ring());
      times++;
      await waitFor(() => expect(names().filter((name) => name === command)).toHaveLength(times));
      await waitFor(() => expect(ring().disabled).toBe(false));
      await settle();
    };
    await choose(CANCELLED);
    expect(letter()).toBeNull();

    await choose(BAD_FILE);
    expect(paper().getByText("不是有效的 JSON 文件")).toBeTruthy();
    expect(paper().getByText("坏文件.json")).toBeTruthy();

    // 看过收起来以后，取消选择不会又把它带出来；同样的问题再出一次才会。
    await closeLetter();
    await choose(CANCELLED);
    expect(letter()).toBeNull();
    await choose(BAD_FILE);
    expect(paper().getByText("不是有效的 JSON 文件")).toBeTruthy();
  });

  it("打开的蓝图不能在岛上编辑时翻出来", async () => {
    desktop(CATALOG, { open_blueprint: () => opened(BLOCKED) });
    await start();
    await userEvent.click(ring());
    expect(await screen.findByText("这份蓝图不能在岛上编辑")).toBeTruthy();
    expect(paper().getByText(mismatched.fileName)).toBeTruthy();
    expect(paper().getByText(/2\.0\.0，与当前目录/)).toBeTruthy();
  });

  it("接连两份蓝图因为同样的原因不能编辑时，第二份也翻出来", async () => {
    const dialog = pending();
    desktop(BLOCKED, { open_blueprint: dialog.reply });
    await start();
    await openLetter("plan");
    await press("换一份蓝图");
    await closeLetter();
    await dialog.finish(opened(refused({ ...mismatched, fileName: "另一份.json" }, useOtherCatalog)));
    expect(ticket("plan").textContent).toContain("另一份");
    await waitFor(() => expect(letter()).not.toBeNull());
    expect(paper().getByText("另一份.json")).toBeTruthy();
  });

  it("等素材包的结果时收起了信纸，出了问题仍会翻出来，取消则不会", async () => {
    let answer!: { resolve: (pack: number | null) => void; reject: (code: string) => void };
    desktop(FURNITURE, {
      open_asset_pack: () => new Promise((resolve, reject) => (answer = { resolve, reject })),
    });
    await start();
    await openLetter("plan");
    await press("选择素材包文件夹");
    await closeLetter();
    answer.resolve(null);
    await settle();
    expect(letter()).toBeNull();

    await openLetter("plan");
    expect(paper().getByText(/没有选择文件夹/)).toBeTruthy();
    await press("选择素材包文件夹");
    // 这时正在看别的信纸。
    await openLetter("device");
    answer.reject("pack_not_readable");
    expect(await screen.findByText("素材包文件夹打不开")).toBeTruthy();
    expect(ticket("plan").getAttribute("aria-expanded")).toBe("true");
    expect(ticket("device").getAttribute("aria-expanded")).toBe("false");
  });

  it.each([
    ["素材目录", "catalog", "旧目录.json", "file_not_found", "文件不存在"],
    ["蓝图", "blueprint", "旧岛.json", "file_permission_denied", "没有读取权限"],
    ["素材包", "pack", "我的图标", "pack_not_readable", "素材包文件夹打不开"],
  ] as const)("上次的%s没能恢复时，打开软件就看到原因", async (_, kind, fileName, code, reason) => {
    const { failure } = failed(fileName, code);
    desktop(kind === "catalog" ? EMPTY : CATALOG, { restore_recent: () => restored({ problems: [{ kind, failure }] }) });
    await start();
    expect(await screen.findByText(reason)).toBeTruthy();
    expect(paper().getByText(fileName)).toBeTruthy();
    expect(ticket("plan").getAttribute("aria-expanded")).toBe("true");
  });

  it("自己翻出来的信纸收起后，焦点在票签上，用键盘的人接着用得了", async () => {
    desktop(EMPTY, { restore_recent: crash });
    await start();
    expect(await screen.findByText(/没有恢复上次打开的内容/)).toBeTruthy();
    await userEvent.keyboard("{Escape}");
    expect(letter()).toBeNull();
    expect(document.activeElement).toBe(ticket("plan"));
  });

  it("启动时后端没有响应，打开软件就看到原因", async () => {
    desktop(EMPTY, { get_snapshot: crash });
    await start();
    expect(await screen.findByText("桌面后端没有响应")).toBeTruthy();
    expect(paper().getByText(/没有打开素材目录/)).toBeTruthy();
  });

  it("上次的蓝图不能在岛上编辑时，打开软件就看到原因", async () => {
    desktop(EMPTY, restoring(BLOCKED));
    await start();
    expect(await screen.findByText("这份蓝图不能在岛上编辑")).toBeTruthy();
    expect(paper().getByText(mismatched.fileName)).toBeTruthy();
  });

  it("上次的内容都恢复了，面前就是那座岛，不翻信纸", async () => {
    desktop(EMPTY, restoring(FURNITURE));
    await start();
    await waitFor(() => expect(ticket("plan").textContent).toMatch(/^4件.*没有发现错误$/));
    await settle();
    expect(letter()).toBeNull();
  });

  it("正在填新建规划时，打开蓝图没有成功也看得到原因", async () => {
    desktop(CATALOG, { open_blueprint: () => BAD_FILE });
    await start();
    await askForNew();
    await userEvent.click(ring());
    expect(await paper().findByText("不是有效的 JSON 文件")).toBeTruthy();
  });

  it("正在填新建规划时，打开的蓝图不能在岛上编辑，也说明原因", async () => {
    desktop(CATALOG, { open_blueprint: () => opened(BLOCKED) });
    await start();
    await askForNew();
    await userEvent.click(ring());
    expect(await screen.findByText("这份蓝图不能在岛上编辑")).toBeTruthy();
    expect(paper().queryByRole("form")).toBeNull();
  });

  it("正在填新建规划时换成了别的蓝图，表单就收起来，再换一份也不会又自己出来", async () => {
    let next = BLOCKED;
    desktop(CATALOG, { open_blueprint: () => opened(next) });
    await start();
    await askForNew();
    expect(paper().queryByRole("form")).not.toBeNull();
    await userEvent.click(ring());
    expect(await screen.findByText("这份蓝图不能在岛上编辑")).toBeTruthy();
    expect(paper().queryByRole("form")).toBeNull();
    next = GROUND;
    await press("换一份蓝图");
    await waitFor(() => expect(ticket("plan").textContent).toMatch(/^100件/));
    expect(paper().queryByRole("form")).toBeNull();
    // 再点「新建」，照样出来。
    await askForNew();
    expect(paper().queryByRole("form")).not.toBeNull();
  });

  it("正在填新建规划时，保存没有成功也看得到原因", async () => {
    desktop(FURNITURE, { save_blueprint: () => failed("计划.json", "disk_full") });
    await start();
    edit();
    await askForNew();
    await userEvent.click(ring());
    expect(await paper().findByText("磁盘空间不足")).toBeTruthy();
  });

  it("新建的是空白平台时，信纸和岛上都这样写，不叫我的岛", async () => {
    desktop(CATALOG, { close_blueprint: () => CATALOG });
    await start();
    const form = await askForNew();
    await userEvent.click(within(form).getByRole("radio", { name: /空白平台/ }));
    await submit(form);
    await waitFor(() => expect(paper().queryByRole("form")).toBeNull());
    expect(paper().getByRole("heading", { level: 2 }).textContent).toBe("空白平台");
    expect(screen.getByRole("region", { name: "空白平台" })).toBeTruthy();
    expect(document.body.textContent).not.toContain("我的岛");
  });

  it("新建没有成功时说明原因", async () => {
    desktop(FURNITURE, { close_blueprint: crash });
    await start();
    await submit(await askForNew());
    expect(await paper().findByText(/桌面后端没有响应/)).toBeTruthy();
  });

  it("新建没有成功时，信纸已经收起了也会翻出来", async () => {
    let fail!: (error: unknown) => void;
    desktop(FURNITURE, { close_blueprint: () => new Promise((_, reject) => (fail = reject)) });
    await start();
    await submit(await askForNew());
    await closeLetter();
    expect(letter()).toBeNull();
    await act(async () => fail(new Error("内部错误")));
    expect(await screen.findByText(/桌面后端没有响应/)).toBeTruthy();
    expect(letter()).not.toBeNull();
  });

  it("蓝图不能在岛上编辑，新建又没有成功时，也说明原因", async () => {
    desktop(BLOCKED, { close_blueprint: crash });
    await start();
    await openLetter("plan");
    await press("新建");
    expect(await paper().findByText(/桌面后端没有响应/)).toBeTruthy();
  });

  it("后来存成了，不再留着先前没有保存的说明", async () => {
    let save = failed("计划.json", "disk_full") as unknown;
    desktop(FURNITURE, { save_blueprint: () => save, open_blueprint: () => CANCELLED });
    await start();
    edit();
    await userEvent.click(ring());
    expect(await screen.findByText("磁盘空间不足")).toBeTruthy();
    // 换蓝图时先问，在那里存成，接着又没有选文件。
    save = { status: "saved", workspace: furniture };
    await press("换一份蓝图");
    const question = await screen.findByRole("dialog", { name: "岛上有没保存的改动" });
    await userEvent.click(within(question).getByRole("button", { name: "保存" }));
    expect(await paper().findByText(/没有选择文件/)).toBeTruthy();
    expect(paper().getByText("已保存")).toBeTruthy();
    expect(paper().queryByText("磁盘空间不足")).toBeNull();
  });

  it("换了一份蓝图后，不再留着上一份没有保存的说明", async () => {
    desktop(FURNITURE, {
      save_blueprint: () => failed("计划.json", "disk_full"),
      open_blueprint: () => opened(GROUND),
    });
    await start();
    edit();
    await userEvent.click(ring());
    expect(await screen.findByText("磁盘空间不足")).toBeTruthy();
    await press("换一份蓝图");
    await userEvent.click(await screen.findByRole("button", { name: "不保存" }));
    expect(await paper().findByText("已保存")).toBeTruthy();
    expect(paper().queryByText("磁盘空间不足")).toBeNull();
  });
});

/** 界面上显示的蓝图，内容由测试给出。岛上编辑的仍是四张长椅。 */
function planOf(parts: Part[], patch: Partial<BlueprintView> = {}): BlueprintView {
  const count = (...kinds: PartKind[]) => parts.filter(({ kind }) => kinds.includes(kind)).length;
  return {
    ...(furniture.blueprint as unknown as BlueprintView),
    parts,
    fillCount: count("fill"),
    entityCount: count("entity"),
    zoneCount: count("zone_keep", "zone_place", "zone_must_be_empty"),
    ...patch,
  };
}
const part = (patch: Partial<Part> = {}): Part => ({
  kind: "entity",
  label: "长椅",
  min: [0, 0, 0],
  size: [1, 1, 1],
  placeableId: "furn_bench_2x1x1",
  name: "旋转长椅",
  rotationDeg: 0,
  ...patch,
});
const zone = (patch: Partial<Part>): Part =>
  part({ kind: "zone_keep", label: "区域 1", placeableId: null, name: null, rotationDeg: null, ...patch });
/** 示意小岛那么大的范围。 */
const ISLAND: BlueprintView["bounds"] = { min: [0, 0, 0], size: [160, 64, 160] };
const NOTHING = { materials: [], materialCount: 0 };

async function showPlan(plan: BlueprintView) {
  desktop(withPlan(plan));
  await start();
  await openSheet("drawing");
}

describe("校验结果", () => {
  it("列出全部错误的中文说明和位置", async () => {
    desktop(BROKEN);
    await start();
    await openSheet("drawing");
    const { errorCount } = broken.check;
    expect(errorCount).toBeGreaterThan(2);
    expect(paper().getByText(`发现 ${errorCount} 处错误`)).toBeTruthy();
    expect(paper().getByText("两处占用同一格")).toBeTruthy();
    expect(paper().getByText("素材目录里没有这个物件")).toBeTruthy();
    expect(paper().getByText("物件 1，涂装 1")).toBeTruthy();
    expect(paper().queryByText(/未收录/)).toBeNull();
    expect(paper().getByText(/数量仅供参考/)).toBeTruthy();
    expect(screen.queryByText(/没有发现错误/)).toBeNull();
  });

  it("目录不匹配或未打开时，不说没有错误", async () => {
    desktop(BLOCKED);
    await start();
    await openSheet("drawing");
    expect(paper().getByText("未完整校验")).toBeTruthy();
    expect(paper().getByText(/没有核对物件的尺寸、角度和涂装/)).toBeTruthy();
    expect(screen.queryByText(/没有发现错误/)).toBeNull();
    // 不知道多大，图上只标出落点。
    expect(paper().getAllByText("未知")).toHaveLength(4);
    expect(paper().getByRole("img", { name: /平面图/ }).querySelectorAll(".pl-app-unknown")).toHaveLength(4);
    expect(button("换一份素材目录").disabled).toBe(false);
  });

  it("没有打开目录时写明尚未校验，在这里打开后重新校验", async () => {
    desktop(ORPHAN, { open_catalog: () => opened(GROUND) });
    await start();
    await openSheet("drawing");
    expect(paper().getByText("尚未校验")).toBeTruthy();
    expect(screen.queryByText(/没有发现错误/)).toBeNull();
    await press("打开素材目录");
    expect(await paper().findByText("没有发现错误")).toBeTruthy();
    expect(ticket("plan").textContent).toMatch(/没有发现错误$/);
    expect(paper().queryByRole("button", { name: /素材目录/ })).toBeNull();
  });

  const halfChecked = { ...broken, check: { ...broken.check, catalogMatches: false } };
  it.each([
    ["没有错误", FURNITURE, "没有发现错误", "没有发现错误", "没有发现错误"],
    ["有错误", BROKEN, "不能在岛上编辑", "有 3 处错误", "发现 3 处错误"],
    ["目录不匹配", BLOCKED, "不能在岛上编辑", "未完整校验", "未完整校验"],
    ["目录不匹配又有错误", refused(halfChecked, useOtherCatalog), "不能在岛上编辑", "有 3 处错误", "发现 3 处错误，且未完整校验"],
    ["没有目录", ORPHAN, "还缺素材目录", "尚未校验", "尚未校验"],
    // 编辑器现在不收下面两种。就算以后收了，票签也不能说错。
    ["有错误但仍能编辑", withPlan(broken), "有 3 处错误", "有 3 处错误", "发现 3 处错误"],
    ["目录不匹配但仍能编辑", withPlan(mismatched), "未完整校验", "未完整校验", "未完整校验"],
  ])("%s时，票签、信纸和平面图说的一致", async (name, before, onTicket, onLetter, onSheet) => {
    desktop(before);
    await start();
    await openLetter("plan");
    expect(ticket("plan").querySelector("small")!.textContent).toBe(onTicket);
    expect(paper().getByText(onLetter, { selector: "strong" })).toBeTruthy();
    const said = [document.body.textContent!];
    await openSheet("drawing");
    expect(paper().getByText(onSheet, { selector: ".pl-app-verdict" })).toBeTruthy();
    said.push(document.body.textContent!);
    // 没有完整校验过的，哪里都不能写成没有错误。
    const fine = name === "没有错误";
    expect(said.map((text) => /没有(发现)?错误/.test(text))).toEqual([fine, fine]);
  });

  it("还没有蓝图时，哪里都不写校验结论", async () => {
    desktop(CATALOG);
    await start();
    await openLetter("plan");
    expect(ticket("plan").textContent).toMatch(/^0件我的岛还没有保存成文件$/);
    expect(document.body.textContent).not.toMatch(/错误|尚未校验|未完整校验/);
    expect(paper().queryByRole("button", { name: "平面图、材料和明细" })).toBeNull();
    // 不知道有这几样的人，也看得出去哪里找。
    expect(paper().getByText("保存成文件后，这里会有校验结果、平面图和材料数量。")).toBeTruthy();
  });

  it("还没有蓝图文件时，信纸封面上也写还没有保存，不写已保存", async () => {
    desktop(CATALOG);
    await start();
    await openLetter("plan");
    expect(paper().getByText("还没有保存成文件")).toBeTruthy();
    expect(paper().queryByText("已保存")).toBeNull();
  });

  it("岛上有没保存的改动时，写明结论说的是文件里的内容", async () => {
    desktop(FURNITURE);
    await start();
    edit();
    await openLetter("plan");
    expect(paper().getByText("没有发现错误").parentElement!.textContent).toContain("这是文件里的内容，保存后会更新");
    await openSheet("drawing");
    expect(paper().getByText(/这里是文件里的内容，保存后会更新/)).toBeTruthy();
    expect(paper().getByRole("row", { name: /furn_bench_2x1x1 4$/ })).toBeTruthy();
  });

  it("极大的数量不丢精度，极大的范围能画出来", async () => {
    const plan = structuredClone(ground.blueprint) as unknown as BlueprintView;
    plan.materials[0]!.quantity = "79228162458924105385300197375";
    plan.bounds.size = [4294967295, 4294967295, 1];
    plan.parts[0]!.size = [4294967295, 4294967295, 1];
    await showPlan(plan);
    expect(paper().getByText("79,228,162,458,924,105,385,300,197,375")).toBeTruthy();
    expect(paper().getByRole("img", { name: /第 0 层/ })).toBeTruthy();
  });

  it("同类错误正好全列出来了，就不说另有几处", async () => {
    const errors = Array.from({ length: 20 }, (_, i) => ({ code: "out_of_bounds", path: `entities[${i}]`, detail: "" }));
    const check = { ...broken.check, errors, errorCount: 20 };
    desktop(refused({ ...broken, check }, (file) => void (file.entities[0]!.at.width_x = 50)));
    await start();
    await openSheet("drawing");
    expect(paper().getByText("发现 20 处错误")).toBeTruthy();
    expect(letter()!.querySelectorAll(".pl-app-problem li")).toHaveLength(20);
    expect(paper().queryByText(/另有|只列出前/)).toBeNull();
  });

  it("同类错误太多时只列一部分，写明的处数与列出的一致", async () => {
    // 后端每种错误最多给 21 处，多的那一处只用来表示后面还有。
    const errors = Array.from({ length: 21 }, (_, i) => ({ code: "out_of_bounds", path: `entities[${i}]`, detail: "" }));
    const check = { ...broken.check, errors, errorCount: 1000 };
    desktop(refused({ ...broken, check }, (file) => void (file.entities[0]!.at.width_x = 50)));
    await start();
    await openSheet("drawing");
    expect(paper().getByText("发现 1,000 处错误")).toBeTruthy();
    expect(paper().getByText("另有更多同类错误。")).toBeTruthy();
    const listed = letter()!.querySelectorAll(".pl-app-problem li").length;
    expect(paper().getByText(/^只列出前/).textContent).toBe(`只列出前 ${listed} 处，共 1,000 处。`);
  });
});

describe("平面图", () => {
  const drawing = () => paper().getByRole("img", { name: /平面图/ });
  const slider = () => paper().getByRole<HTMLInputElement>("slider", { name: "高度层 y" });
  const showLayer = (y: number) => fireEvent.change(slider(), { target: { value: String(y) } });
  const layerOf = (y: number, count: number) =>
    paper().getByRole("img", { name: `第 ${y} 层平面图，本层有 ${count} 处摆放` });
  const shapes = (kind: PartKind) => [...drawing().querySelectorAll(`.pl-app-part[data-kind="${kind}"]`)];
  const frame = () => drawing().querySelector(".pl-app-frame")!;

  /** 图上的一块占着哪些格，按图边的刻度换算。边线往里收了一点，所以往外取整。 */
  function cells(shape: Element, axis: "x" | "z"): [from: number, to: number] {
    const [at, size, anchor] = axis === "x" ? ["x", "width", "middle"] : ["y", "height", "end"];
    const px = (element: Element, name: string) => Number(element.getAttribute(name));
    const marks = [...drawing().querySelectorAll(`.pl-app-ticks text[text-anchor="${anchor}"]`)].filter((text) =>
      /^\d+$/.test(text.textContent!),
    );
    const [first, last] = [marks[0]!, marks.at(-1)!];
    const origin = Number(first.textContent);
    const cell = (px(last, at!) - px(first, at!)) / (Number(last.textContent) - origin);
    // 第一个刻度就在图框的边上。
    const from = origin + (px(shape, at!) - px(frame(), at!)) / cell;
    const round = (value: number) => Math.round(value * 1000) / 1000;
    return [Math.floor(round(from)), Math.ceil(round(from + px(shape, size!) / cell))];
  }
  const range = () => [cells(frame(), "x"), cells(frame(), "z")];

  it("按高度分层显示", async () => {
    const plan = structuredClone(furniture.blueprint) as unknown as BlueprintView;
    plan.bounds.size[1] = 3;
    plan.parts[0]!.min[1] = 2;
    await showPlan(plan);
    expect(layerOf(0, 3)).toBeTruthy();
    showLayer(2);
    expect(layerOf(2, 1)).toBeTruthy();
  });

  it("先停在最低的、有东西的一层，不停在只有区域的层", async () => {
    const parts = [
      part({ min: [40, 9, 40] }),
      part({ label: "高柜", min: [40, 6, 42], size: [2, 3, 1] }),
      zone({ min: [30, 0, 30], size: [20, 64, 20] }),
    ];
    await showPlan(planOf(parts, { bounds: ISLAND }));
    expect(layerOf(6, 1)).toBeTruthy();
    expect([slider().min, slider().value, slider().max]).toEqual(["0", "6", "63"]);
    // 三格高的占着 6、7、8 层，第 9 层是另一件。
    const names = () => shapes("entity").map((shape) => shape.textContent);
    showLayer(8);
    expect(names()).toEqual(["高柜：旋转长椅"]);
    showLayer(9);
    expect(names()).toEqual(["长椅：旋转长椅"]);
    showLayer(10);
    expect(layerOf(10, 0)).toBeTruthy();
  });

  it("只裁出有东西的那一片，位置仍与刻度对得上", async () => {
    const parts = [
      part({ min: [96, 6, 40], size: [2, 1, 1] }),
      part({ kind: "fill", label: "填充 1", min: [100, 6, 44], size: [3, 1, 2] }),
    ];
    await showPlan(planOf(parts, { bounds: ISLAND }));
    expect(paper().getByText(/只画出有东西的这一片/)).toBeTruthy();
    expect([cells(shapes("entity")[0]!, "x"), cells(shapes("entity")[0]!, "z")]).toEqual([[96, 98], [40, 41]]);
    expect([cells(shapes("fill")[0]!, "x"), cells(shapes("fill")[0]!, "z")]).toEqual([[100, 103], [44, 46]]);
    // 东西占着 x 96 到 103、z 40 到 46，四周只多留几格。
    const [x, z] = range();
    for (const [[from, to], least, most] of [[x!, 96, 103], [z!, 40, 46]] as const) {
      expect(from).toBeLessThan(least);
      expect(from).toBeGreaterThan(least - 8);
      expect(to).toBeGreaterThan(most);
      expect(to).toBeLessThan(most + 8);
    }
    // 裁的只是图，范围照实写。
    expect(paper().getByText("160 × 64 × 160 格")).toBeTruthy();
  });

  it("只有一个方向裁掉了空白，也写明只画出有东西的一片", async () => {
    await showPlan(planOf([part({ min: [0, 0, 80], size: [160, 1, 40] })], { bounds: ISLAND }));
    const [x, z] = range();
    expect(x).toEqual([0, 160]);
    expect(z![1] - z![0]).toBeLessThan(160);
    expect(paper().getByText(/只画出有东西的这一片/)).toBeTruthy();
  });

  it("东西铺满整个范围时不裁，也不说只画了一片", async () => {
    await showPlan(ground.blueprint as unknown as BlueprintView);
    expect(range()).toEqual([[0, 10], [0, 10]]);
    expect(paper().queryByText(/只画出/)).toBeNull();
  });

  it("东西靠着边时，多留的几格不超出蓝图的范围", async () => {
    await showPlan(planOf([part({ min: [0, 0, 158], size: [1, 1, 2] })], { bounds: ISLAND }));
    const [x, z] = range();
    expect(x![0]).toBe(0);
    expect(z![1]).toBe(160);
  });

  it("东西全摆到了范围外面时，画出整个范围", async () => {
    const bounds: BlueprintView["bounds"] = { min: [0, 0, 0], size: [20, 4, 20] };
    await showPlan(planOf([part({ min: [500, 9, 500] })], { bounds }));
    expect(range()).toEqual([[0, 20], [0, 20]]);
    // 它在第 9 层，蓝图最高只到第 3 层。
    expect(layerOf(3, 0)).toBeTruthy();
  });

  it("空蓝图画出整个范围，写明没有要摆放的物件", async () => {
    await showPlan(planOf([], { bounds: ISLAND, ...NOTHING }));
    expect(layerOf(0, 0)).toBeTruthy();
    expect(range()).toEqual([[0, 160], [0, 160]]);
    expect(paper().queryByText(/只画出/)).toBeNull();
    expect(paper().getByText("这份蓝图没有要摆放的物件。")).toBeTruthy();
    expect(paper().queryByRole("region", { name: "蓝图明细" })).toBeNull();
  });

  it("只有区域的蓝图也能画，图例和明细里都有区域", async () => {
    const zones = [
      zone({ min: [60, 0, 60], size: [10, 4, 10] }),
      zone({ kind: "zone_must_be_empty", label: "区域 2", min: [72, 0, 60], size: [4, 2, 4] }),
    ];
    await showPlan(planOf(zones, { bounds: ISLAND, ...NOTHING }));
    expect(cells(shapes("zone_keep")[0]!, "x")).toEqual([60, 70]);
    expect(cells(shapes("zone_must_be_empty")[0]!, "x")).toEqual([72, 76]);
    expect(range()[0]![0]).toBeGreaterThan(50);
    const rows = within(paper().getByRole("region", { name: "蓝图明细" })).getAllByRole("row").slice(1);
    expect(rows.map((row) => within(row).getAllByRole("cell")[0]!.textContent)).toEqual(["保留区", "须为空区"]);
    expect(within(paper().getByRole("figure")).getByText("须为空区")).toBeTruthy();
  });

  it("区域不在最底层时，只有区域的蓝图也停在看得见它们的一层", async () => {
    await showPlan(planOf([zone({ min: [60, 6, 60], size: [10, 4, 10] })], { bounds: ISLAND, ...NOTHING }));
    expect(shapes("zone_keep")).toHaveLength(1);
  });

  it("范围为零的蓝图写明画不出来，其余内容照常", async () => {
    await showPlan(planOf([], { bounds: { min: [0, 0, 0], size: [10, 0, 10] }, ...NOTHING }));
    expect(paper().getByText(/尺寸为零，画不出平面图/)).toBeTruthy();
    expect(paper().queryByRole("img", { name: /平面图/ })).toBeNull();
    expect(paper().getByRole("heading", { name: "材料数量" })).toBeTruthy();
  });

  const tower = planOf([part(), part({ min: [2, 7, 2] })], { bounds: { min: [0, 0, 0], size: [6, 8, 6] } });

  it("看着平面图时换成了矮一些的蓝图，不会停在已经不存在的层", async () => {
    const low = planOf([part()], { fileName: "矮的.json", bounds: { min: [0, 0, 0], size: [6, 3, 6] } });
    const dialog = pending();
    desktop(withPlan(tower), { open_blueprint: dialog.reply });
    await start();
    await openLetter("plan");
    await press("换一份蓝图");
    // 新的还没读完，接着看原来那份。
    await openSheet("drawing");
    showLayer(7);
    expect(layerOf(7, 1)).toBeTruthy();
    await dialog.finish(opened(withPlan(low)));
    expect(paper().getByRole("heading", { level: 2, name: "矮的.json" })).toBeTruthy();
    expect(paper().getByRole("img", { name: /^第 [0-2] 层平面图/ })).toBeTruthy();
  });

  it("换一份蓝图后重新铺开，从新的那份最低的、有东西的一层看起", async () => {
    const other = { ...tower, fileName: "另一份.json", parts: [part({ min: [2, 3, 2] })], entityCount: 1 };
    desktop(withPlan(tower), { open_blueprint: () => opened(withPlan(other)) });
    await start();
    await openSheet("drawing");
    showLayer(7);
    await openLetter("plan");
    await press("换一份蓝图");
    await waitFor(() => expect(paper().getByRole("heading", { level: 2, name: "另一份" })).toBeTruthy());
    await openSheet("drawing");
    expect(layerOf(3, 1)).toBeTruthy();
  });

  /** 新规划交上去、还没换好时，又铺开了平面图。 */
  async function drawWhileClosing(replies: Record<string, Reply> = {}) {
    const closing = pending();
    const { calls } = desktop(FURNITURE, { close_blueprint: closing.reply, ...replies });
    await start();
    await submit(await askForNew());
    await openSheet("drawing");
    await closing.finish(CATALOG);
    return calls;
  }

  it("开着的时候蓝图没了，信纸自己收起，票签和快捷键都不当它还开着", async () => {
    const calls = await drawWhileClosing({ pad_state: () => padViews.keys, pad_close: () => undefined });
    expect(letter()).toBeNull();
    expect(ticket("plan").getAttribute("aria-expanded")).toBe("false");
    expect(ticket("plan").closest("[data-open]")).toBeNull();
    expect(document.activeElement).toBe(ticket("plan"));
    // 悬浮手柄开着。没有信纸要收，Esc 就轮到它。
    const closed = () => calls.filter(([name]) => name === "pad_close").length;
    expect(closed()).toBe(0);
    await userEvent.keyboard("{Escape}");
    expect(closed()).toBe(1);
    // 点一下票签是抽出信纸，不是收起。
    await userEvent.click(ticket("plan"));
    expect(paper().getByRole("heading", { level: 2, name: "我的岛" })).toBeTruthy();
  });

  it("蓝图没了以后再打开一份，平面图不会自己又铺开", async () => {
    await drawWhileClosing({ open_blueprint: () => opened(GROUND) });
    await userEvent.click(ring());
    await waitFor(() => expect(ticket("plan").textContent).toMatch(/^100件/));
    await settle();
    expect(letter()).toBeNull();
  });
});

describe("材料和明细", () => {
  const materials = (count: number) =>
    Array.from({ length: count }, (_, i) => ({ placeableId: `item_${i + 1}`, name: `物件 ${i + 1}`, quantity: "1" }));
  const section = () => paper().getByRole("heading", { name: "材料数量" }).parentElement!;
  const listed = () => [...section().querySelectorAll("tbody code")].map((id) => id.textContent);
  const ids = (from: number, to: number) => materials(to).slice(from - 1).map((one) => one.placeableId);

  it("材料多时分页，每一项都翻得到", async () => {
    await showPlan(planOf([part()], { materials: materials(120), materialCount: 120 }));
    expect(button("上一页").disabled).toBe(true);
    expect(listed()).toEqual(ids(1, 50));
    await press("下一页");
    expect(paper().getByText("第 2 / 3 页")).toBeTruthy();
    expect(listed()).toEqual(ids(51, 100));
    await press("下一页");
    expect(listed()).toEqual(ids(101, 120));
    expect(button("下一页").disabled).toBe(true);
    await press("上一页");
    expect(listed()).toEqual(ids(51, 100));
    expect(paper().queryByText(/仅显示/)).toBeNull();
  });

  it("一页放得下时不分页", async () => {
    await showPlan(planOf([part()], { materials: materials(50), materialCount: 50 }));
    expect(listed()).toEqual(ids(1, 50));
    expect(paper().queryByRole("navigation", { name: "材料分页" })).toBeNull();
  });

  it.each([
    ["一样多", 120, 50],
    ["少了很多", 3, 3],
  ])("保存后材料%s时，从第一页看起", async (_, count, first) => {
    const holding = (total: number) => planOf([part()], { materials: materials(total), materialCount: total });
    desktop(withPlan(holding(120)), {
      save_blueprint: () => ({ status: "saved", workspace: { ...furniture, blueprint: holding(count) } }),
    });
    await start();
    edit();
    await openSheet("drawing");
    await press("下一页");
    await press("下一页");
    expect(listed()).toEqual(ids(101, 120));
    await userEvent.click(ring());
    await waitFor(() => expect(paper().queryByText(/岛上有没保存的改动/)).toBeNull());
    expect(listed()).toEqual(ids(1, first));
  });

  it("没有列全时写明只列了多少，总数仍是真实的", async () => {
    // 后端最多给 500 项，总数另外给出。
    const parts = [
      ...Array.from({ length: 300 }, (_, i) => part({ kind: "fill", label: `填充 ${i + 1}`, min: [i % 20, 0, 0] })),
      ...Array.from({ length: 200 }, (_, i) => part({ label: `bench-${i}`, min: [i % 20, 0, 4] })),
    ];
    const totals = { fillCount: 300, entityCount: 1000, zoneCount: 45, materialCount: 812 };
    await showPlan(planOf(parts, { materials: materials(500), ...totals }));
    expect(paper().getByText(/材料过多，仅显示前 500 项/)).toBeTruthy();
    expect(paper().getByText("第 1 / 10 页")).toBeTruthy();
    expect(paper().getByText(/^300 处填充，1,000 个物件，45 个区域。/)).toBeTruthy();
    expect(paper().getByRole("region", { name: "蓝图明细" }).querySelectorAll("tbody tr")).toHaveLength(500);
    expect(paper().getByText("只列出前 500 处，共 1,345 处。")).toBeTruthy();
    expect(paper().getByText("内容较多，只画出前 500 处，共 1,345 处。")).toBeTruthy();
  });

  it("明细里角度是 0 也写出来，目录里没有名字的写编号", async () => {
    await showPlan(planOf([part({ rotationDeg: 0 }), part({ label: "认不出的", name: null, placeableId: "furn_unknown", rotationDeg: 90 })]));
    const rows = within(paper().getByRole("region", { name: "蓝图明细" })).getAllByRole("row").slice(1);
    const cells = rows.map((row) => within(row).getAllByRole("cell").map((cell) => cell.textContent));
    expect(cells.map((row) => row.at(-1))).toEqual(["0°", "90°"]);
    expect(cells.map((row) => row[1])).toEqual(["旋转长椅", "furn_unknown"]);
  });

  it("全都列出来了，就不说只列了一部分", async () => {
    await showPlan(furniture.blueprint as unknown as BlueprintView);
    const rows = paper().getByRole("region", { name: "蓝图明细" }).querySelectorAll("tbody tr");
    expect(rows).toHaveLength(furniture.blueprint.parts.length);
    expect(paper().getByText(/^0 处填充，4 个物件，3 个区域。/)).toBeTruthy();
    expect(paper().queryByText(/只列出|只画出|仅显示/)).toBeNull();
  });

  describe("没有画全时，剩下的可能在图外，也可能就在这一层", () => {
    beforeEach(async () => {
      const parts = Array.from({ length: 500 }, (_, i) => part({ min: [i % 50, 6, Math.floor(i / 50)] }));
      await showPlan(planOf(parts, { bounds: ISLAND, entityCount: 1200 }));
      expect(paper().getByText("内容较多，只画出前 500 处，共 1,200 处。")).toBeTruthy();
    });

    it("不说有东西的地方都在图上", () => {
      expect(paper().queryByText(/有东西的这一片/)).toBeNull();
    });

    it("不把画出来的说成这一层的总数", () => {
      expect(paper().queryByRole("img", { name: /本层有 500 处摆放/ })).toBeNull();
    });
  });
});

describe("素材目录不能用来规划", () => {
  /** 后端认得，编辑器不认得。 */
  const strange = { ...catalogFile, schema_version: "9.0.0" } as unknown as Snapshot["editor"]["catalog"];

  it.each([
    ["没有蓝图时说是目录的问题", null, "这份素材目录不能用来规划"],
    ["开着蓝图时，说的是这份蓝图不能编辑", furniture.blueprint, "这份蓝图不能在岛上编辑"],
  ])("%s，写着是哪一份、为什么、怎么办", async (_, blueprint, title) => {
    const { workspace } = snapshot({ ...furniture, blueprint }, null);
    desktop({ workspace, editor: { catalog: strange, blueprint: blueprint && (furnitureFile as never) } });
    await start();
    // 不用点，信纸自己翻出来。
    const problem = (await screen.findByText(title)).closest(".pl-app-problem")!;
    expect(letter()!.contains(problem)).toBe(true);
    expect(problem.textContent).toContain((blueprint ?? furniture.catalog).fileName);
    expect(problem.textContent).toContain("素材目录的版本或坐标约定不受支持");
    expect(problem.textContent).toMatch(/换(一份|用匹配的)素材目录/);
    expect(letter()!.querySelectorAll(".pl-app-problem")).toHaveLength(1);
  });

  it("物件列表的位置写明没有物件可摆，点一下翻出写着原因的信纸", async () => {
    const made = vi.spyOn(EditorSession, "island");
    const { workspace } = snapshot({ ...furniture, blueprint: null }, null);
    desktop({ workspace, editor: { catalog: strange, blueprint: null } });
    await start();
    await closeLetter();
    // 没有三维画面，点不到岛上，直接让会话进地块。铺着的那座示意小岛是最后建的。
    const sketch = made.mock.results.findLast((one) => one.type === "return")!.value as EditorSession;
    act(() => sketch.enterPlot(98, 86));
    const island = within(document.querySelector<HTMLElement>(".pl-island")!);
    expect(island.getByText(/^打开的素材目录不能用来规划。/)).toBeTruthy();
    expect(island.queryByText(/有了素材目录，才知道有哪些物件/)).toBeNull();
    await userEvent.click(island.getByRole("button", { name: "看原因和办法" }));
    expect(paper().getByText("这份素材目录不能用来规划")).toBeTruthy();
  });
});

describe("不能在岛上编辑的蓝图", () => {
  const card = () => document.querySelector<HTMLElement>('[data-card="island"]')!;

  it.each([
    ["目录不匹配", BLOCKED, "mismatched"],
    ["缺素材目录", ORPHAN, "blueprint_m1_ground_10x10"],
  ])("%s时，票签和信纸上是它的文件名，小图说明里没有，那里铺的不是它", async (_, before, name) => {
    desktop(before);
    await start();
    await openLetter("plan");
    expect(paper().getByRole("heading", { level: 2, name })).toBeTruthy();
    expect(ticket("plan").textContent).toContain(name);
    for (const place of [letter()!, ticket("plan")]) expect(place.textContent).not.toContain("我的岛");
    await closeLetter();
    await swap();
    expect(within(card()).getByRole("button", { name: "让我的岛做主角" })).toBeTruthy();
    expect(card().textContent).not.toContain(name);
  });

  it("换成能编辑的，小图说明里就是它的名字", async () => {
    desktop(BLOCKED, { open_blueprint: () => opened(FURNITURE) });
    await start();
    await openLetter("plan");
    await press("换一份蓝图");
    await waitFor(() => expect(paper().queryByText("这份蓝图不能在岛上编辑")).toBeNull());
    await closeLetter();
    await swap();
    expect(within(card()).getByRole("button", { name: "让blueprint_rotating_furniture做主角" })).toBeTruthy();
  });

  it("仍可查看平面图、材料和校验结果", async () => {
    desktop(BLOCKED);
    await start();
    await openSheet("drawing");
    expect(paper().getByRole("heading", { level: 2, name: "mismatched.json" })).toBeTruthy();
    expect(paper().getByRole("img", { name: /平面图/ })).toBeTruthy();
    expect(paper().getByRole("row", { name: /furn_bench_2x1x1 4$/ })).toBeTruthy();
  });

  it("票签上的件数，缺目录时与打开目录后一样，不把一整片填充当成一件", async () => {
    desktop(ORPHAN, { open_catalog: () => opened(GROUND) });
    await start();
    const count = () => /\d+件/.exec(ticket("plan").textContent!)?.[0];
    const before = count();
    await userEvent.click(ring());
    await waitFor(() => expect(count()).toBe("100件"));
    // 数不准时可以不写，不能写错。
    expect([undefined, "100件"]).toContain(before);
  });

  it.each<[string, Partial<BlueprintView>]>([
    ["种类太多，后端没有列全", { materials: [{ placeableId: "a", name: null, quantity: "7" }], materialCount: 2 }],
    ["一整片大得离谱", { materials: [{ placeableId: "a", name: null, quantity: "79228162495817593519834398720" }], materialCount: 1 }],
  ])("%s时，票签上不写件数", async (_, patch) => {
    desktop(orphan(patch));
    await start();
    expect(ticket("plan").textContent).not.toMatch(/[\d+∞]\s*件|e\+/);
    expect(ticket("plan").querySelector("svg")).not.toBeNull();
  });
});

describe("素材目录", () => {
  const search = () => paper().getByRole<HTMLInputElement>("searchbox");
  const { entries } = furniture.catalog;

  it("按名称或编号查找素材", async () => {
    desktop(FURNITURE);
    await start();
    await openSheet("catalog");
    expect(paper().getByText(`${entries.length} 个结果`)).toBeTruthy();
    await userEvent.type(search(), "FURN_bench");
    expect(paper().getByText("1 个结果")).toBeTruthy();
    expect(paper().getByRole("rowheader", { name: /旋转长椅/ })).toBeTruthy();
    await userEvent.type(search(), "不存在");
    expect(paper().getByText(/没有符合条件/)).toBeTruthy();
    await userEvent.clear(search());
    await userEvent.type(search(), "石灯笼 青苔");
    expect(paper().getByText("1 个结果")).toBeTruthy();
  });

  it("按分类筛选素材", async () => {
    desktop(FURNITURE);
    await start();
    await openSheet("catalog");
    const wanted = entries.filter((e) => e.category === entries[0]!.category);
    expect(wanted.length).toBeLessThan(entries.length);
    await userEvent.selectOptions(paper().getByRole("combobox", { name: "分类" }), entries[0]!.category);
    expect(paper().getByText(`${wanted.length} 个结果`)).toBeTruthy();
  });

  it("没有分类的条目选「未分类」找得到；打分类的名字、不管大小写都查得到", async () => {
    const changed = entries.map((e, i) => (i < 2 ? { ...e, category: null, name: `${e.name} DX` } : e));
    desktop(snapshot({ ...furniture, catalog: { ...furniture.catalog, entries: changed } }, furnitureFile));
    await start();
    await openSheet("catalog");
    const category = paper().getByRole("combobox", { name: "分类" });
    await userEvent.selectOptions(category, within(category).getByRole("option", { name: "未分类（2）" }));
    expect(paper().getByText("2 个结果")).toBeTruthy();
    await userEvent.selectOptions(category, within(category).getByRole("option", { name: "全部" }));
    for (const [words, name, total] of [
      ["料理", /田园浓汤/, entries.filter((e) => `${e.name}${e.category}`.includes("料理")).length],
      ["dx", /红砖方块 DX/, 2],
    ] as const) {
      await userEvent.clear(search());
      await userEvent.type(search(), words);
      expect(paper().getByText(`${total} 个结果`)).toBeTruthy();
      expect(paper().getByRole("rowheader", { name })).toBeTruthy();
    }
  });

  it("只看可摆放的，数目与封面上写的一致", async () => {
    desktop(FURNITURE);
    await start();
    await openSheet("catalog");
    const placeable = entries.filter((e) => e.placeable !== null).length;
    expect(placeable).toBeLessThan(entries.length);
    await userEvent.click(paper().getByRole("checkbox", { name: "只看可摆放" }));
    expect(paper().getByText(`${placeable} 个结果`)).toBeTruthy();
    expect(paper().queryByText("不可摆放")).toBeNull();
    const cover = paper().getByText(/种可摆放物件/).textContent;
    expect(cover).toContain(`${placeable} 种可摆放物件，${entries.length - placeable} 种物品`);
  });

  it("往下翻过以后，行号仍对得上；换了查找词、分类或勾选，都从第一条看起", async () => {
    const many = Array.from({ length: 300 }, (_, i) => ({ ...entries[0]!, id: `item_${i + 1}`, category: i < 200 ? "多的" : "少的" }));
    desktop(snapshot({ ...furniture, catalog: { ...furniture.catalog, entries: many } }, furnitureFile));
    await start();
    await openSheet("catalog");
    const region = () => paper().getByRole("region", { name: "素材条目" });
    const down = () => {
      region().scrollTop = 53 * 100;
      fireEvent.scroll(region());
    };
    for (const change of [
      () => userEvent.type(search(), "item"),
      () => userEvent.selectOptions(paper().getByRole("combobox", { name: "分类" }), "多的"),
      () => userEvent.click(paper().getByRole("checkbox", { name: "只看可摆放" })),
    ]) {
      down();
      const first = region().querySelector("tbody code")!;
      const nth = Number(first.textContent.replace("item_", ""));
      expect(nth).toBeGreaterThan(50);
      // 第一行是表头。
      expect(first.closest("tr")!.getAttribute("aria-rowindex")).toBe(String(nth + 1));
      await change();
      expect(region().scrollTop).toBe(0);
    }
  });

  it("能不能自动施工照实写：样本只供离线测试，实机核验过的才算开放，没开放的写未开放", async () => {
    const [sample, checked, closed] = entries.filter((e) => e.placeable !== null);
    const placeable = (e: (typeof entries)[number], patch: object) => ({ ...e, placeable: { ...e.placeable!, ...patch } });
    const three = [
      placeable(sample!, { autoBuildSupported: true, verification: "sample_declared" }),
      placeable(checked!, { autoBuildSupported: true, verification: "hardware_l4" }),
      placeable(closed!, { autoBuildSupported: false, verification: "hardware_l4" }),
    ];
    desktop(snapshot({ ...furniture, catalog: { ...furniture.catalog, entries: three } }, furnitureFile));
    await start();
    await openSheet("catalog");
    const rows = within(paper().getByRole("region", { name: "素材条目" })).getAllByRole("row").slice(1);
    expect(rows.map((row) => within(row).getAllByRole("cell").at(-1)!.textContent)).toEqual(["仅离线测试", "数据已开放", "未开放"]);
  });

  it("换了素材目录，从头开始查找", async () => {
    const dialog = pending();
    desktop(FURNITURE, { open_catalog: dialog.reply });
    await start();
    await openLetter("plan");
    await press("换一份素材目录");
    await openSheet("catalog");
    await userEvent.type(search(), "长椅");
    expect(paper().getByText("1 个结果")).toBeTruthy();
    const catalog = { ...furniture.catalog, fileName: "另一份目录.json" };
    await dialog.finish(opened(snapshot({ ...furniture, catalog }, furnitureFile)));
    expect(paper().getByRole("heading", { name: "另一份目录.json" })).toBeTruthy();
    expect(search().value).toBe("");
    expect(paper().getByText(`${entries.length} 个结果`)).toBeTruthy();
  });
});

describe("素材包图标", () => {
  const manifest = {
    schema_version: "resourcepack/0.1",
    name: "测试图标",
    asset_key_pattern: "test:item/{id}",
    icon_path_template: "icons/{id:04d}.png",
  };
  const encode = (value: unknown) => new TextEncoder().encode(JSON.stringify(value)).buffer;
  /** 只有文件头的 PNG：jsdom 不解码图片。 */
  const png = Uint8Array.of(137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 8, 0, 0, 0, 8);
  const total = 3000;
  /** 目录里有三千个条目。岛上的物件不在这个素材包里，只有素材目录会读图标。 */
  const many = snapshot(
    {
      catalog: {
        ...furniture.catalog,
        entries: Array.from({ length: total }, (_, i) => ({
          ...furniture.catalog.entries[0]!,
          id: String(i + 1),
          assetKey: `test:item/${i + 1}`,
          name: "奖杯",
        })),
      },
      blueprint: null,
    },
    null,
  );
  /** 岛上的物件也用这个素材包的图标。 */
  const everywhere: Snapshot = {
    ...many,
    editor: {
      ...many.editor,
      catalog: {
        ...catalogFile,
        placeables: catalogFile.placeables.map((p, i) => ({ ...p, asset_key: `test:item/${i + 1}` })),
      } as Snapshot["editor"]["catalog"],
    },
  };
  const read = ({ path }: Record<string, unknown>) => {
    if (path === "pack.json") return encode(manifest);
    if (path === "icons/0002.png") throw "file_not_found";
    return png.buffer;
  };
  const live = new Set<string>();
  beforeEach(() => {
    live.clear();
    let next = 0;
    vi.stubGlobal(
      "URL",
      class extends URL {
        static override createObjectURL = () => {
          const url = `blob:test/${next++}`;
          live.add(url);
          return url;
        };
        static override revokeObjectURL = (url: string) => void live.delete(url);
      },
    );
  });
  type Calls = ReturnType<typeof desktop>["calls"];
  const reads = (calls: Calls) =>
    calls.filter(([name]) => name === "read_asset_pack_file").map(([, { pack, path }]) => ({ pack, path }));
  const images = () => [...document.querySelectorAll<HTMLImageElement>(".pl-app-entries img")];
  const islandImages = () => document.querySelectorAll(".pl-palette img.pl-asset-icon");
  const region = () => paper().getByRole("region", { name: "素材条目" });
  const scrollTo = (row: number) => {
    region().scrollTop = 53 * row;
    fireEvent.scroll(region());
  };
  const lost = { kind: "pack", ...failed("我的图标", "pack_not_readable") } as const;

  it("选上以后素材包又读不出来，信纸上说明原因", async () => {
    let reads = 0;
    const readOnce = (args: Record<string, unknown>) => {
      if (++reads > 1) throw "pack_not_readable";
      return read(args);
    };
    desktop(many, { restore_recent: () => restored({ pack: 3 }), read_asset_pack_file: readOnce });
    await start();
    await openLetter("plan");
    expect(await paper().findByText(/^素材包没有载入：素材包文件夹打不开/)).toBeTruthy();
  });

  it("恢复上次的素材包，只读取看得见的图标，收起后全部释放", async () => {
    const { calls } = desktop(many, { restore_recent: () => restored({ pack: 3 }), read_asset_pack_file: read });
    await start();
    await openLetter("plan");
    expect(await paper().findByText("测试图标")).toBeTruthy();
    await openSheet("catalog");
    await waitFor(() => expect(images().length).toBeGreaterThan(5));
    expect(reads(calls).every(({ pack }) => pack === 3)).toBe(true);
    expect(reads(calls).length).toBeLessThan(30);
    expect(paper().getAllByRole("row").length).toBeLessThan(40);

    scrollTo(2000);
    expect(paper().getByText("2001")).toBeTruthy();
    await waitFor(() => expect(reads(calls).some(({ path }) => path === "icons/2001.png")).toBe(true));
    expect(reads(calls).length).toBeLessThan(60);
    await waitFor(() => expect(live.size).toBeGreaterThan(5));

    await closeLetter();
    await settle();
    expect(live.size).toBe(0);
  });

  it("停用素材包后，素材目录和岛上都换回默认外观，图标全部释放", async () => {
    const { calls, names } = desktop(everywhere, {
      restore_recent: () => restored({ pack: 3 }),
      read_asset_pack_file: read,
      close_asset_pack: () => undefined,
    });
    await start();
    await waitFor(() => expect(islandImages().length).toBeGreaterThan(5));
    await openLetter("plan");
    await press("停用素材包");
    await waitFor(() => expect(islandImages()).toHaveLength(0));
    expect(live.size).toBe(0);
    expect(names()).toContain("close_asset_pack");
    expect(paper().queryByText("测试图标")).toBeNull();
    const before = reads(calls).length;
    await openSheet("catalog");
    await settle();
    expect(images()).toHaveLength(0);
    expect(reads(calls)).toHaveLength(before);
  });

  it("提供贴图和模型的素材包，写明在岛上显示，不去读图标", async () => {
    const textures = { format: "pokoloom-asset-pack", format_version: "0.1", name: "测试贴图", assets: {} };
    const { calls } = desktop(many, {
      restore_recent: () => restored({ pack: 3 }),
      read_asset_pack_file: () => encode(textures),
    });
    await start();
    await openLetter("plan");
    expect((await paper().findByText("测试贴图")).parentElement!.textContent).toMatch(/提供贴图和模型，在岛上显示。$/);
    await openSheet("catalog");
    await settle();
    expect(images()).toHaveLength(0);
    expect(reads(calls).every(({ path }) => path === "pack.json")).toBe(true);
  });

  it("素材目录反复打开、岛上同时也要图标时，慢盘上一起读的不超过 6 个，每个不超过 2 MiB", async () => {
    let inflight = 0;
    let peak = 0;
    const limits: unknown[] = [];
    const waiting: (() => void)[] = [];
    const slowRead = ({ path, maxBytes }: Record<string, unknown>) => {
      if (path === "pack.json") return encode(manifest);
      limits.push(maxBytes);
      inflight++;
      peak = Math.max(peak, inflight);
      return new Promise<ArrayBuffer>((done) =>
        waiting.push(() => {
          inflight--;
          done(png.buffer);
        }),
      );
    };
    desktop(everywhere, { restore_recent: () => restored({ pack: 3 }), read_asset_pack_file: slowRead });
    try {
      await start();
      await openSheet("catalog");
      await waitFor(() => expect(inflight).toBe(6));
      // 6 个慢读还没有结果，就收起又打开，再把岛换成小图。
      await closeLetter();
      await openSheet("catalog");
      await closeLetter();
      await swap();
      await openSheet("catalog");
      await settle();
      expect(peak).toBe(6);
      expect(limits.length).toBeGreaterThan(0);
      expect(limits.every((limit) => limit === 2 * 1024 * 1024)).toBe(true);
    } finally {
      // 名额是全局共用的，读完才会归还，不能留给后面的测试。
      while (waiting.length > 0) {
        waiting.shift()!();
        await act(() => new Promise<void>((done) => setTimeout(done, 0)));
      }
    }
  });

  it("后端返回 file_too_large 时视为永久不可用，反复滚回不再重复读取", async () => {
    let hugeReads = 0;
    desktop(many, {
      restore_recent: () => restored({ pack: 3 }),
      read_asset_pack_file: ({ path }) => {
        if (path === "pack.json") return encode(manifest);
        if (path === "icons/0001.png") {
          hugeReads++;
          throw "file_too_large";
        }
        return png.buffer;
      },
    });
    await start();
    await openSheet("catalog");
    await waitFor(() => expect(hugeReads).toBe(1));
    // 滚远再滚回：若是临时错误会最多重试 3 次；永久超限只读 1 次。
    scrollTo(2000);
    await waitFor(() => expect(paper().getByText("2001")).toBeTruthy());
    scrollTo(0);
    await waitFor(() => expect(paper().getByText("1")).toBeTruthy());
    await settle();
    expect(hugeReads).toBe(1);
  });

  it("上次的素材包不在时说明原因；取消选择后提示和入口还在；可以不再使用", async () => {
    const { names } = desktop(FURNITURE, {
      restore_recent: () => restored({ problems: [lost] }),
      open_asset_pack: () => null,
      close_asset_pack: () => undefined,
    });
    await start();
    expect(await screen.findByText("素材包文件夹打不开")).toBeTruthy();
    expect(paper().getByText("我的图标")).toBeTruthy();
    await press("选择素材包文件夹");
    await waitFor(() => expect(names()).toContain("open_asset_pack"));
    await waitFor(() => expect(button("选择素材包文件夹").disabled).toBe(false));
    expect(paper().getByText("素材包文件夹打不开")).toBeTruthy();

    await press("不再使用上次的素材包");
    await waitFor(() => expect(paper().queryByText("素材包文件夹打不开")).toBeNull());
    expect(names()).toContain("close_asset_pack");
    expect(paper().queryByRole("button", { name: /不再使用|停用/ })).toBeNull();
  });

  it("选择和停用的命令本身失败时也有提示，入口还在", async () => {
    desktop(FURNITURE, {
      restore_recent: () => restored({ problems: [lost] }),
      open_asset_pack: crash,
      close_asset_pack: crash,
    });
    await start();
    await screen.findByText("素材包文件夹打不开");
    await press("选择素材包文件夹");
    expect(await paper().findByText("桌面后端没有响应")).toBeTruthy();
    await press("不再使用上次的素材包");
    await waitFor(() => expect(button("选择素材包文件夹").disabled).toBe(false));
    expect(paper().getByText("桌面后端没有响应")).toBeTruthy();
    expect(button("不再使用上次的素材包").disabled).toBe(false);
  });

  it("恢复命令本身失败时照常启动，翻出信纸说明", async () => {
    const { names } = desktop(FURNITURE, { restore_recent: crash, close_asset_pack: () => undefined });
    await start();
    expect(await screen.findByText(/没有恢复上次打开的内容/)).toBeTruthy();
    expect(paper().getByText(furniture.catalog.fileName)).toBeTruthy();
    expect(ticket("plan").textContent).toMatch(/^4件/);
    await press("不再使用上次的素材包");
    await waitFor(() => expect(paper().queryByText(/没有恢复上次打开的内容/)).toBeNull());
    expect(names()).toContain("close_asset_pack");
  });

  it("上次的位置迟迟没有响应时，界面照常可用；手动选的不会被晚到的结果盖住", async () => {
    const late = pending();
    const { calls } = desktop(EMPTY, {
      restore_recent: late.reply,
      open_asset_pack: () => 9,
      keep_asset_pack: () => undefined,
      read_asset_pack_file: read,
      open_catalog: () => opened(many),
    });
    await launchEarly();
    expect(ticket("plan").textContent).toContain("正在打开上次的");
    await openLetter("plan");
    expect(paper().getByText(/正在打开上次的素材目录/)).toBeTruthy();
    await press("打开素材目录");
    await press("选择素材包文件夹");
    await openSheet("catalog");
    await waitFor(() => expect(images().length).toBeGreaterThan(5));
    await late.finish(restored({ pack: 3, problems: [{ ...lost, kind: "catalog" }, lost] }));
    await settle();
    // 晚到的问题也不会把信纸换掉。
    expect(paper().getByRole("region", { name: "素材条目" })).toBeTruthy();
    expect(screen.queryByText(/正在打开上次/)).toBeNull();
    expect(images().length).toBeGreaterThan(5);
    expect(reads(calls).every(({ pack }) => pack === 9)).toBe(true);
    await openLetter("plan");
    expect(paper().queryByText("素材包文件夹打不开")).toBeNull();
  });

  it.each([
    ["素材目录", EMPTY, "open_catalog"],
    ["蓝图", CATALOG, "open_blueprint"],
  ] as const)("正在选文件时，票签上的圈不能再点：%s", async (_, now, command) => {
    const dialog = pending();
    desktop(now, { [command]: dialog.reply });
    await start();
    const mark = () => ring() as HTMLButtonElement;
    expect(mark().disabled).toBe(false);
    await userEvent.click(mark());
    expect(mark().disabled).toBe(true);
    await dialog.finish(CANCELLED);
    expect(mark().disabled).toBe(false);
  });

  it("上次的还没读完，自己先打开了一份目录，就不再说正在打开上次的", async () => {
    const late = pending();
    desktop(EMPTY, { restore_recent: late.reply, open_catalog: () => opened(CATALOG) });
    await launchEarly();
    await openLetter("plan");
    expect(paper().getByText(/正在打开上次的素材目录/)).toBeTruthy();
    await press("打开素材目录");
    expect(await paper().findByText(furniture.catalog.fileName)).toBeTruthy();
    expect(paper().queryByText(/正在打开上次的素材目录/)).toBeNull();
    await late.finish(restored({}));
  });

  it("本来没有素材包时，没有选成也不说仍使用原来的", async () => {
    let reply: () => unknown = () => null;
    desktop(FURNITURE, { open_asset_pack: () => reply() });
    await start();
    await openLetter("plan");
    await press("选择素材包文件夹");
    expect(await paper().findByText(/没有选择文件夹/)).toBeTruthy();
    expect(paper().queryByText(/原来的素材包/)).toBeNull();
    reply = crash;
    await press("选择素材包文件夹");
    expect(await paper().findByText("桌面后端没有响应")).toBeTruthy();
    expect(paper().queryByText(/原来的素材包/)).toBeNull();
  });

  it("正在做别的文件操作时，也不能停用素材包", async () => {
    const dialog = pending();
    desktop(many, {
      restore_recent: () => restored({ pack: 3 }),
      read_asset_pack_file: read,
      open_blueprint: dialog.reply,
    });
    await start();
    await openLetter("plan");
    await paper().findByText("测试图标");
    expect(button("停用素材包").disabled).toBe(false);
    await press("打开蓝图");
    expect(button("停用素材包").disabled).toBe(true);
    await dialog.finish(CANCELLED);
    expect(button("停用素材包").disabled).toBe(false);
  });

  it("什么都还没打开时，信纸上不写岛的名字", async () => {
    desktop(EMPTY);
    await start();
    await openLetter("plan");
    expect(paper().getByRole("heading", { level: 2 }).textContent).toBe("蓝图和素材目录");
  });

  it("晚到的素材目录会显示出来", async () => {
    const late = pending();
    let now = EMPTY;
    desktop(EMPTY, { restore_recent: late.reply, get_snapshot: () => now });
    await launchEarly();
    await openLetter("plan");
    now = FURNITURE;
    await late.finish(restored({ catalog: true }));
    const { length } = furniture.catalog.entries;
    expect(await paper().findByText(new RegExp(`${length} 个条目`))).toBeTruthy();
    await openSheet("catalog");
    expect(paper().getByText(`${length} 个结果`)).toBeTruthy();
  });

  it("慢盘启动时用户已手动打开目录并修改规划，晚到的恢复不得重新取快照或重置编辑器", async () => {
    const late = pending();
    let now = EMPTY;
    // 岛上的长椅还没存成文件，晚到的是另一份蓝图。jsdom 里没有三维画面，不能真的用鼠标摆。
    const planning = snapshot({ ...furniture, blueprint: null }, furnitureFile);
    const { names } = desktop(EMPTY, {
      restore_recent: late.reply,
      get_snapshot: () => now,
      open_catalog: () => opened(planning),
    });
    await launchEarly();
    await userEvent.click(ring());
    await waitFor(() => expect(ticket("plan").textContent).toMatch(/^4件/));
    await waitFor(() => expect(document.querySelector(".pl-island")).toBeTruthy());
    edit();
    const snapshots = () => names().filter((name) => name === "get_snapshot").length;
    const before = snapshots();
    now = GROUND;
    await late.finish(restored({ catalog: true, blueprint: true }));
    await settle();
    expect(snapshots()).toBe(before);
    expect(ticket("plan").textContent).toMatch(/^0件.*改动没保存$/);
    expect(document.querySelector(".pl-island .pl-status")!.textContent).toContain("还没放东西，改动没保存");
  });

  it("正在取恢复出来的蓝图时，用户又打开了别的目录，晚到的那份不得换掉它", async () => {
    const late = pending();
    const slow = pending();
    let now: unknown = EMPTY;
    let asked = 0;
    desktop(EMPTY, {
      restore_recent: late.reply,
      get_snapshot: () => (++asked === 2 ? slow.reply() : now),
      open_catalog: () => opened((now = CATALOG) as Snapshot),
    });
    await launchEarly();
    await late.finish(restored({ catalog: true, blueprint: true }));
    expect(asked).toBe(2);
    await userEvent.click(ring());
    await waitFor(() => expect(ticket("plan").textContent).toMatch(/^0件.*还没有保存成文件$/));
    await slow.finish(FURNITURE);
    await settle();
    expect(ticket("plan").textContent).toMatch(/^0件.*还没有保存成文件$/);
  });

  it("旧素材包清单还在读取时用户换了包，晚到的旧包不得盖住新选的", async () => {
    const old = pending();
    const { calls } = desktop(many, {
      restore_recent: () => restored({ pack: 3 }),
      open_asset_pack: () => 4,
      keep_asset_pack: () => undefined,
      read_asset_pack_file: ({ pack, path }) => {
        if (path !== "pack.json") return png.buffer;
        return pack === 3 ? old.reply() : encode({ ...manifest, name: "新素材包" });
      },
    });
    await start();
    await waitFor(() => expect(reads(calls)).toContainEqual({ pack: 3, path: "pack.json" }));
    await openLetter("plan");
    await press("选择素材包文件夹");
    expect(await paper().findByText("新素材包")).toBeTruthy();
    await openSheet("catalog");
    await waitFor(() => expect(images().length).toBeGreaterThan(5));

    await old.finish(encode({ ...manifest, name: "旧素材包" }));
    await settle();
    expect(images().length).toBeGreaterThan(5);
    await openLetter("plan");
    expect(paper().getByText("新素材包")).toBeTruthy();
    expect(paper().queryByText("旧素材包")).toBeNull();
    expect(reads(calls).filter(({ pack, path }) => pack === 3 && path !== "pack.json")).toHaveLength(0);
  });

  it.each([
    ["不是 JSON", "{", /不是有效的 JSON/],
    ["版本不支持", JSON.stringify({ ...manifest, schema_version: "resourcepack/9" }), /版本不受支持/],
    ["模板不合法", JSON.stringify({ ...manifest, icon_path_template: "../{id}.png" }), /或 \.\. 目录/],
    ["没有清单", null, /文件夹里没有 pack\.json/],
  ])("选中的文件夹%s时说明原因，保留并继续使用原来的素材包，不记住新的", async (_, text, reason) => {
    const { calls, names } = desktop(many, {
      restore_recent: () => restored({ pack: 3 }),
      open_asset_pack: () => 4,
      read_asset_pack_file: (args) => {
        if (args.pack !== 4) return read(args);
        if (text === null) throw "file_not_found";
        return new TextEncoder().encode(text).buffer;
      },
    });
    await start();
    await openLetter("plan");
    await paper().findByText("测试图标");
    await press("换一个素材包");
    expect(await paper().findByText(reason)).toBeTruthy();
    expect(paper().getByText(/仍使用原来的素材包/)).toBeTruthy();
    expect(paper().getByText("测试图标")).toBeTruthy();
    await openSheet("catalog");
    await waitFor(() => expect(images().length).toBeGreaterThan(5));
    expect(names()).not.toContain("keep_asset_pack");
    expect(reads(calls).filter(({ pack }) => pack === 4)).toEqual([{ pack: 4, path: "pack.json" }]);
  });

  it("选对之后才记住新的素材包", async () => {
    const { calls } = desktop(many, {
      open_asset_pack: () => 4,
      keep_asset_pack: () => undefined,
      read_asset_pack_file: read,
    });
    await start();
    await openLetter("plan");
    await press("选择素材包文件夹");
    expect(await paper().findByText("测试图标")).toBeTruthy();
    const steps = calls.map(([name, { pack }]) => `${name} ${String(pack)}`);
    const kept = steps.indexOf("keep_asset_pack 4");
    expect(kept).toBeGreaterThan(steps.indexOf("read_asset_pack_file 4"));
    await openSheet("catalog");
    await waitFor(() => expect(images().length).toBeGreaterThan(5));
  });

  it("记住的素材包后来变坏时，启动后说明原因，可以不再使用", async () => {
    const { names } = desktop(FURNITURE, {
      restore_recent: () => restored({ pack: 3 }),
      read_asset_pack_file: () => encode([]),
      close_asset_pack: () => undefined,
    });
    await start();
    expect(await screen.findByText(/版本不受支持/)).toBeTruthy();
    await press("不再使用上次的素材包");
    await waitFor(() => expect(paper().queryByText(/版本不受支持/)).toBeNull());
    expect(names()).toContain("close_asset_pack");
  });
});
