import { emit } from "@tauri-apps/api/event";
import { EditorSession, readCatalog, vec } from "@pokoloom/island-editor/core";
import type { ControllerClient } from "@pokoloom/virtual-gamepad";
import { MockControllerClient } from "@pokoloom/virtual-gamepad/mock";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import furnitureFile from "../../../../examples/blueprint_rotating_furniture.json";
import catalogFile from "../../../../tools/catalog/samples/catalog.sample.json";
import type { Snapshot, Workspace } from "../api";
import furniture from "../api/fixtures/furniture.json";
import mismatched from "../api/fixtures/mismatched-blueprint.json";
import padViews from "../api/fixtures/pad.json";
import {
  EMPTY,
  FURNITURE,
  GROUND,
  closeLetter,
  desktop,
  isolate,
  lead,
  letter,
  openLetter,
  openSheet,
  snapshot,
  start,
  swap,
  ticket,
} from "../test/desktop";

isolate();
// 编辑器单独成块，先载入，不算在第一个测试的时间里。
beforeAll(() => import("./Editor"));
afterEach(() => void vi.useRealTimers());

const outOfReach = (element: Element) => element.matches(":disabled") || element.closest("[inert]") !== null;
// jsdom 不认 inert，也不会把焦点从停用的按钮上收走。照浏览器的做法补上，下面关于焦点的测试才作数。
const { focus } = HTMLElement.prototype;
HTMLElement.prototype.focus = function (options) {
  if (!outOfReach(this)) focus.call(this, options);
};
new MutationObserver(() => {
  if (!outOfReach(document.activeElement!)) return;
  // 停用的按钮不理会 blur()，借一个马上拿走的元素把焦点带走。
  const decoy = document.body.appendChild(document.createElement("button"));
  decoy.focus();
  decoy.remove();
}).observe(document, { subtree: true, attributeFilter: ["disabled", "inert"] });

const find = (selector: string) => document.querySelector<HTMLElement>(selector)!;
/** 此刻用鼠标或 Tab 够得着的东西。 */
const reachable = () =>
  [...document.querySelectorAll<HTMLElement>("button, input, select, summary, [tabindex='0']")].filter(
    (one) => !outOfReach(one),
  );
/** 点 `inside` 里的按钮，不写就是在开着的信纸里。够不着的点不了。 */
async function click(name: string, inside = letter()!) {
  const button = within(inside).getByRole("button", { name });
  expect(outOfReach(button)).toBe(false);
  await userEvent.click(button);
}
/** 焦点在哪个按钮上。 */
const focused = () => document.activeElement!.closest("button")?.textContent;
const heading = () => within(letter()!).getByRole("heading", { level: 2 }).textContent;

const editor = () => find(".pl-island");
/** 岛上写着放了多少件。 */
const written = () => find(".pl-island .pl-status p");
const locked = () => editor().closest("[inert]") !== null;
/** 删掉全部四张长椅，留下没保存的改动。 */
function edit() {
  fireEvent.keyDown(editor(), { key: "a", ctrlKey: true });
  fireEvent.keyDown(editor(), { key: "Delete" });
  expect(written().textContent).toBe("还没放东西，改动没保存");
}
/** 蓝图票签右上角的那一圈：写着下一步，或盖着邮戳。 */
const mark = () => ticket("plan").parentElement!.querySelector<HTMLElement>(".pl-app-ticket-mark")!;
/** 停过之后，设备票签上也写着「急停」，所以只在右下角找。 */
const estop = () => within(find(".pl-app-hand")).getByRole<HTMLButtonElement>("button", { name: /急停/ });

const question = () => screen.queryByRole("dialog", { name: "岛上有没保存的改动" });
const answer = (name: string) => click(name, question()!);
/** 点到询问旁边的空白处，焦点就不在询问里了。 */
const clickAside = () => userEvent.click(question()!.parentElement!);

/** 打开软件，等到岛能用。`start` 回来时岛可能刚画出来，再等它开始听会话的变化。 */
async function begin(client?: ControllerClient) {
  await start(client);
  await act(async () => {});
}
/** 打开软件，连上模拟的设备。 */
async function beginConnected() {
  const client = new MockControllerClient();
  await begin(client);
  await openLetter("device");
  await click("连接");
  await waitFor(() => expect(estop().disabled).toBe(false));
  await closeLetter();
  return client;
}
/** 翻出蓝图信纸，铺开新建的表单。 */
async function openForm() {
  await openLetter("plan");
  await click("新建");
  return within(letter()!).findByRole("form", { name: "新建规划" });
}

const opened = (next: Snapshot) => () => ({ status: "opened", snapshot: next });
/** 有目录，没有蓝图：在示意小岛上从头规划。 */
const blank = () => snapshot({ ...furniture, blueprint: null }, null);
const SAVED = { status: "saved", workspace: furniture };
const refused = (code: string) => ({ status: "failed", failure: { fileName: "计划.json", code, detail: "" } });
/** 还没有结果的后端调用，由测试决定何时完成。 */
function pending() {
  let finish!: (value: unknown) => void;
  const result = new Promise((resolve) => {
    finish = resolve;
  });
  return { reply: () => result, finish: (value: unknown) => act(async () => finish(value)) };
}
/** 刷新页面。返回有没有放行。 */
const leaves = () => fireEvent(window, new Event("beforeunload", { cancelable: true }));

describe("岛上的规划", () => {
  it("互换、开关信纸之后，计划、改动和撤销记录都还在，并同步未保存状态", async () => {
    const { calls } = desktop(FURNITURE);
    await begin();
    const mounted = editor();
    edit();
    expect(calls.at(-1)).toEqual(["set_unsaved", { epoch: 1, revision: expect.any(Number), unsaved: true }]);
    await openSheet("drawing");
    expect(within(letter()!).getByText(/保存后会更新/)).toBeTruthy();
    await closeLetter();
    await swap();
    expect(lead()).toBe("game");
    await openLetter("plan");
    expect(within(letter()!).getByText("有未保存的改动")).toBeTruthy();
    await swap();
    expect(lead()).toBe("island");
    await closeLetter();
    expect(editor()).toBe(mounted);
    expect(written().textContent).toBe("还没放东西，改动没保存");
    await click("撤销", editor());
    expect(written().textContent).toContain("4 件");
  });

  it("从信纸里打开的内容，岛、票签和信纸都是同一份", async () => {
    desktop(FURNITURE, { open_blueprint: opened(GROUND) });
    await begin();
    await openLetter("plan");
    await click("换一份蓝图");
    await waitFor(() => expect(written().textContent).toBe("100 件，都还在纸上"));
    expect(within(editor()).getByText("范围 10×1×10")).toBeTruthy();
    expect(screen.getByRole("region", { name: "blueprint_m1_ground_10x10" })).toBeTruthy();
    expect(ticket("plan").textContent).toContain("100件");
    expect(heading()).toBe("blueprint_m1_ground_10x10");
    await click("平面图、材料和明细");
    expect(heading()).toBe("blueprint_m1_ground_10x10.json");
  });

  it("未保存状态同步不上时会重试，仍不成功就提醒，也拦住刷新", async () => {
    let broken = true;
    const { calls } = desktop(FURNITURE, {
      set_unsaved: () => {
        if (broken) throw new Error("断开");
      },
      mark_unsaved_sync_unknown: () => undefined,
      save_blueprint: () => SAVED,
    });
    const tries = (unsaved: boolean) =>
      calls.filter(([name, args]) => name === "set_unsaved" && args.unsaved === unsaved).length;
    const warning = () => screen.queryByText(/暂时不能确认改动有没有保存/);
    await begin();
    await waitFor(() => expect(warning()).toBeTruthy(), { timeout: 3000 });
    expect(tries(false)).toBe(3);
    expect(calls).toContainEqual(["mark_unsaved_sync_unknown", { epoch: 1 }]);
    // 还没有改动，但不知道后端记着什么，宁可多问一次。
    expect(leaves()).toBe(false);
    edit();
    await waitFor(() => expect(tries(true)).toBe(3), { timeout: 3000 });
    expect(warning()).toBeTruthy();
    broken = false;
    await click("保存蓝图", mark());
    await waitFor(() => expect(warning()).toBeNull());
    expect(leaves()).toBe(true);
  });

  it("关闭保护没有启动起来时也提醒，并拦住刷新", async () => {
    desktop(FURNITURE, {
      begin_close_session: () => {
        throw new Error("断开");
      },
    });
    await begin();
    expect(await screen.findByText(/暂时不能确认改动有没有保存/)).toBeTruthy();
    expect(leaves()).toBe(false);
  });

  it("只在有未保存的改动时拦住刷新", async () => {
    desktop(FURNITURE, { save_blueprint: () => SAVED });
    await begin();
    expect(leaves()).toBe(true);
    edit();
    expect(leaves()).toBe(false);
    await openLetter("plan");
    await click("保存");
    await within(letter()!).findByText("已保存");
    expect(leaves()).toBe(true);
  });

  it("关窗口时后端来问有没有没保存的改动，照岛上此刻的样子回答", async () => {
    const { calls } = desktop(FURNITURE, { confirm_close_state: () => undefined, save_blueprint: () => SAVED });
    /** 后端问一次，界面答的是什么。 */
    const asked = async (token: number) => {
      await act(() => emit("pokoloom://close-check", { token }));
      return calls.filter(([name]) => name === "confirm_close_state").at(-1)?.[1];
    };
    await begin();
    expect(await asked(1)).toMatchObject({ token: 1, epoch: 1, unsaved: false });
    edit();
    expect(await asked(2)).toMatchObject({ token: 2, epoch: 1, unsaved: true });
    await click("保存蓝图", mark());
    await waitFor(() => expect(mark().textContent).toBe("已存"));
    expect(await asked(3)).toMatchObject({ token: 3, epoch: 1, unsaved: false });
  });

  it("目录不匹配时说明原因，仍可查看平面图和新建", async () => {
    const file = { ...furnitureFile, catalog_ref: { ...furnitureFile.catalog_ref, catalog_version: "2.0.0" } };
    const { names } = desktop(snapshot({ ...furniture, blueprint: mismatched }, file), { close_blueprint: blank });
    const made = vi.spyOn(EditorSession, "island");
    await begin();
    // 不用点，信纸自己翻出来。
    expect(within(letter()!).getByText("这份蓝图不能在岛上编辑")).toBeTruthy();
    expect(within(letter()!).getByText(/2\.0\.0，与当前目录/)).toBeTruthy();
    expect(ticket("plan").textContent).toContain("不能在岛上编辑");
    await click("平面图、材料和明细");
    expect(within(letter()!).getByText("材料数量")).toBeTruthy();
    await openLetter("plan");
    // 岛上铺着的不是这份蓝图，没有要问的，也不用填表。
    await click("新建");
    await waitFor(() => expect(names().at(-1)).toBe("close_blueprint"));
    expect(within(letter()!).queryByText("这份蓝图不能在岛上编辑")).toBeNull();
    expect(written().textContent).toBe("还没放东西");
    act(() => (made.mock.results.at(-1)!.value as EditorSession).enterPlot(98, 86));
    expect(within(editor()).getByText("范围 160×64×160")).toBeTruthy();
  });

  it("没有素材目录时引导先打开，票签、信纸和物件列表里都能打开", async () => {
    const made = vi.spyOn(EditorSession, "island");
    const { names } = desktop(EMPTY, { open_catalog: () => ({ status: "cancelled" }) });
    await begin();
    expect(ticket("plan").textContent).toContain("打开后能摆东西");
    await click("打开素材目录", mark());
    await openLetter("plan");
    expect(within(letter()!).getByText(/先打开素材目录/)).toBeTruthy();
    await click("打开素材目录");
    // 没有三维画面，点不到岛上，直接让会话进地块。
    act(() => (made.mock.results[0]!.value as EditorSession).enterPlot(98, 86));
    expect(within(editor()).getByText(/有了素材目录，才知道有哪些物件/)).toBeTruthy();
    await click("打开素材目录", editor());
    await waitFor(() => expect(names()).toEqual(["get_snapshot", "open_catalog", "open_catalog", "open_catalog"]));
  });

  it("没有素材目录时铺开的示意小岛只能看不能摆，不算没保存的改动，也不拦刷新", async () => {
    const made = vi.spyOn(EditorSession, "island");
    const { calls, names } = desktop(EMPTY, { open_catalog: opened(blank()) });
    await begin();
    const sketch = made.mock.results[0]!.value as EditorSession;
    act(() => {
      sketch.enterPlot(98, 86);
      sketch.hover(vec(98, 6, 86));
    });
    const picture = within(editor()).getByRole("application");
    for (const key of ["1", "b", "Enter", "g", "Enter", "Enter"]) fireEvent.keyDown(picture, { key });
    expect(written().textContent).toBe("示意小岛，还不能摆东西");
    const slots = within(within(editor()).getByRole("list", { name: "快捷栏" })).getAllByRole<HTMLButtonElement>("button");
    expect(slots.every((slot) => slot.disabled)).toBe(true);
    expect(calls).not.toContainEqual(["set_unsaved", expect.objectContaining({ unsaved: true })]);
    expect(leaves()).toBe(true);

    await openLetter("plan");
    expect(screen.queryByRole("button", { name: /保存|新建/ })).toBeNull();
    // 没有要保存的，打开目录时不用问。
    await click("打开素材目录");
    expect(question()).toBeNull();
    expect(names()).toEqual(["get_snapshot", "open_catalog"]);
    expect(within(letter()!).getByRole("button", { name: "新建" })).toBeTruthy();
  });
});

describe("询问没保存的改动", () => {
  it.each([
    ["换目录", "换一份素材目录", "open_catalog"],
    ["换蓝图", "换一份蓝图", "open_blueprint"],
  ])("%s前先问，返回时什么都不变", async (_, opener, command) => {
    const { names } = desktop(FURNITURE, { [command]: opened(GROUND) });
    await begin();
    edit();
    await openLetter("plan");
    await click(opener);
    // 没连设备，急停本来就停用，够得着的只有这三个按钮。
    expect(reachable()).toEqual(within(question()!).getAllByRole("button"));
    // 急停和它的结果不能跟着一起被禁用。
    expect(estop().closest("[inert]")).toBeNull();
    expect(find(".pl-app-stop-result").closest("[inert]")).toBeNull();
    await userEvent.keyboard("{Escape}");
    expect(question()).toBeNull();
    expect(focused()).toBe(opener);
    expect(names()).toEqual(["get_snapshot"]);
    await click(opener);
    await answer("不保存");
    await waitFor(() => expect(written().textContent).toBe("100 件，都还在纸上"));
    expect(names()).toEqual(["get_snapshot", command]);
    expect(within(letter()!).queryByText("有未保存的改动")).toBeNull();
  });

  it.each([
    ["保存", "先存好，再打开", ["save_blueprint", "open_blueprint"], "100 件，都还在纸上"],
    ["不保存", "丢下改动，直接打开", ["open_blueprint"], "100 件，都还在纸上"],
    ["返回", "不打开，改动还在", [], "还没放东西，改动没保存"],
  ])("选「%s」：%s", async (choice, _, commands, after) => {
    const { names } = desktop(FURNITURE, { save_blueprint: () => SAVED, open_blueprint: opened(GROUND) });
    await begin();
    edit();
    await openLetter("plan");
    await click("换一份蓝图");
    await answer(choice);
    await waitFor(() => expect(written().textContent).toBe(after));
    expect(question()).toBeNull();
    expect(names()).toEqual(["get_snapshot", ...commands]);
  });

  it("一弹出来焦点就在「保存」上，直接按回车是保存，不会丢下改动", async () => {
    const { names } = desktop(FURNITURE, { save_blueprint: () => SAVED, open_blueprint: opened(GROUND) });
    await begin();
    edit();
    await openLetter("plan");
    await click("换一份蓝图");
    expect(focused()).toBe("保存");
    await userEvent.keyboard("{Enter}");
    await waitFor(() => expect(written().textContent).toBe("100 件，都还在纸上"));
    expect(names()).toEqual(["get_snapshot", "save_blueprint", "open_blueprint"]);
  });

  it("除了急停，别的都够不着，按 F 也不互换", async () => {
    desktop(FURNITURE);
    const client = await beginConnected();
    edit();
    await openLetter("plan");
    await click("换一份蓝图");
    expect(reachable()).toEqual([estop(), ...within(question()!).getAllByRole("button")]);
    await swap();
    await clickAside();
    await swap();
    expect(lead()).toBe("island");
    await userEvent.click(estop());
    await waitFor(() => expect(client.getState().connection).toBe("stopped"));
    expect(find(".pl-app-stop-result").textContent).toContain("急停");
    // 停的是设备，还在等用户回答。
    expect(question()).toBeTruthy();
  });

  it.each([
    ["焦点在询问上", async () => {}],
    ["焦点点到旁边去了", clickAside],
  ])("%s，按 Esc 都只取消询问，其余不变，焦点回到原来的按钮", async (_, move) => {
    const { calls } = desktop(FURNITURE);
    await begin();
    // 全选再转一下：有没保存的改动，也有选中的物件。
    fireEvent.keyDown(editor(), { key: "a", ctrlKey: true });
    fireEvent.keyDown(editor(), { key: "r" });
    expect(written().textContent).toBe("4 件，都还在纸上，改动没保存");
    expect(within(editor()).getByText("已选 4 个物件")).toBeTruthy();
    // 之后才打开浮窗、把键盘交给主机：键盘归主机时，岛的快捷键不响应，上面那两下就按不出来。
    await act(() => emit("pad", { ...padViews.keys, version: 1000 }));
    await openLetter("plan");
    await click("换一份蓝图");
    const seen = () => [lead(), editor().textContent, ticket("plan").textContent, calls.length];
    const [paper, before] = [letter(), seen()];
    await move();
    // 浏览器里，询问一取消，后面的监听者看到的已经是能操作的界面，所以这一下不能再传下去。
    const passed = vi.fn();
    document.addEventListener("keydown", passed);
    await userEvent.keyboard("{Escape}");
    document.removeEventListener("keydown", passed);
    expect(passed).not.toHaveBeenCalled();
    expect(question()).toBeNull();
    expect(letter()).toBe(paper);
    expect(seen()).toEqual(before);
    expect(focused()).toBe("换一份蓝图");
  });

  it("没存成时原因留在询问里，再选返回，焦点仍回到原来的按钮", async () => {
    const waiting = pending();
    const { names } = desktop(FURNITURE, { save_blueprint: waiting.reply });
    await begin();
    edit();
    await openLetter("plan");
    await click("换一份蓝图");
    await answer("保存");
    await waitFor(() => expect(names()).toContain("save_blueprint"));
    await waiting.finish(refused("disk_full"));
    expect(within(question()!).getByText("磁盘空间不足")).toBeTruthy();
    await answer("返回");
    expect(question()).toBeNull();
    expect(names()).toEqual(["get_snapshot", "save_blueprint"]);
    expect(written().textContent).toBe("还没放东西，改动没保存");
    expect(focused()).toBe("换一份蓝图");
  });

  it("选了保存，却在选存到哪里时取消了：改动没有存下来，不能接着打开，仍在问", async () => {
    const { names } = desktop(FURNITURE, {
      save_blueprint: () => ({ status: "cancelled" }),
      open_blueprint: opened(GROUND),
    });
    await begin();
    edit();
    await openLetter("plan");
    await click("换一份蓝图");
    await answer("保存");
    await waitFor(() => expect(names()).toContain("save_blueprint"));
    await act(async () => {});
    expect(question()).toBeTruthy();
    expect(within(letter()!).queryByText("正在保存…")).toBeNull();
    expect(names()).toEqual(["get_snapshot", "save_blueprint"]);
    expect(written().textContent).toBe("还没放东西，改动没保存");
  });

  it("选了不保存但取消选文件时，改动仍在", async () => {
    desktop(FURNITURE, { open_blueprint: () => ({ status: "cancelled" }) });
    await begin();
    edit();
    await openLetter("plan");
    await click("换一份蓝图");
    await answer("不保存");
    await within(letter()!).findByText(/没有选择文件/);
    expect(question()).toBeNull();
    expect(written().textContent).toBe("还没放东西，改动没保存");
    expect(within(letter()!).getByText("有未保存的改动")).toBeTruthy();
  });
});

describe("保存", () => {
  it("提交岛上的内容，存好后清除未保存标记，平面图换成存下的内容，还能撤销", async () => {
    const exported = vi.spyOn(EditorSession.prototype, "exportBlueprint");
    const { calls } = desktop(FURNITURE, {
      save_blueprint: ({ text }) => {
        const { entities, fills, zones } = JSON.parse(String(text)) as Record<string, unknown[]>;
        const workspace = structuredClone(furniture) as unknown as Workspace;
        Object.assign(workspace.blueprint!, {
          fileName: "改过的.json",
          entityCount: entities!.length,
          fillCount: fills!.length,
          zoneCount: zones!.length,
          materialCount: 0,
          materials: [],
        });
        return { status: "saved", workspace };
      },
    });
    await begin();
    edit();
    await openLetter("plan");
    await click("保存");
    await within(letter()!).findByText("已保存");
    const [, sent] = calls.find(([name]) => name === "save_blueprint")!;
    expect(JSON.parse(String(sent.text))).toMatchObject({ entities: [], catalog_ref: furnitureFile.catalog_ref });
    expect(exported).toHaveBeenCalledTimes(1);
    expect(calls.at(-1)).toEqual(["set_unsaved", { epoch: 1, revision: expect.any(Number), unsaved: false }]);
    expect(written().textContent).toBe("还没放东西");
    await click("平面图、材料和明细");
    expect(heading()).toBe("改过的.json");
    expect(within(letter()!).getByText("这份蓝图没有要摆放的物件。")).toBeTruthy();
    // 编辑会话没有更换，撤销记录还在。
    await click("撤销", editor());
    expect(written().textContent).toContain("4 件");
  });

  it.each([
    ["没存成", "信纸翻出来说明原因", refused("disk_full"), "磁盘空间不足"],
    ["取消", "什么都不弹", { status: "cancelled" }, null],
  ])("从票签保存，%s时%s，改动和标记都保留", async (_, __, outcome, reason) => {
    let reply: unknown = outcome;
    const { names } = desktop(FURNITURE, { save_blueprint: () => reply });
    await begin();
    edit();
    await click("保存蓝图", mark());
    await waitFor(() => expect(names()).toEqual(["get_snapshot", "save_blueprint"]));
    await act(async () => {});
    if (reason) {
      expect(within(letter()!).getByText(reason)).toBeTruthy();
      expect(within(letter()!).getByText("有未保存的改动")).toBeTruthy();
    } else expect(letter()).toBeNull();
    expect(written().textContent).toBe("还没放东西，改动没保存");
    expect(ticket("plan").textContent).toContain("改动没保存");
    expect(leaves()).toBe(false);
    // 再存一次，存好了就不再提原来的原因。
    reply = SAVED;
    await click("保存蓝图", mark());
    await waitFor(() => expect(ticket("plan").textContent).toContain("没有发现错误"));
    if (reason) expect(within(letter()!).queryByText(reason)).toBeNull();
  });

  it("等待保存期间的改动仍算未保存", async () => {
    const waiting = pending();
    desktop(FURNITURE, { save_blueprint: waiting.reply });
    await begin();
    edit();
    await click("保存蓝图", mark());
    // 界面此时已停用，直接派发按键模拟漏进来的改动。
    fireEvent.keyDown(editor(), { key: "z", ctrlKey: true });
    fireEvent.keyDown(editor(), { key: "r" });
    fireEvent.keyDown(editor(), { key: "y", ctrlKey: true });
    await waiting.finish(SAVED);
    expect(locked()).toBe(false);
    expect(written().textContent).toBe("还没放东西，改动没保存");
    expect(ticket("plan").textContent).toContain("改动没保存");
    expect(leaves()).toBe(false);
  });
});

describe("文件操作期间", () => {
  it.each([
    ["保存", "保存", "save_blueprint", SAVED],
    ["换蓝图", "换一份蓝图", "open_blueprint", { status: "cancelled" }],
    ["换目录", "换一份素材目录", "open_catalog", { status: "cancelled" }],
    ["选素材包", "选择素材包文件夹", "open_asset_pack", null],
    ["新建", "新建", "close_blueprint", blank()],
  ])("%s时编辑器和其他文件操作停用，急停照常", async (name, label, command, outcome) => {
    const waiting = pending();
    const { names } = desktop(FURNITURE, { [command]: waiting.reply });
    const client = await beginConnected();
    await openLetter("plan");
    if (name === "新建") await openForm();
    const operations = () =>
      within(letter()!).getAllByRole<HTMLButtonElement>("button", { name: /^(保存|打开|换一|选择|正在)/ });
    expect(locked()).toBe(false);
    expect(operations().some((one) => one.disabled)).toBe(false);
    const first = within(letter()!).getByRole("button", { name: label });
    // 界面停用之前连着点，也只执行一次。
    act(() => {
      for (const one of [first, first, ...operations()]) one.click();
    });
    await waitFor(() => expect(names()).toContain(command));
    expect(locked()).toBe(true);
    expect(operations().every((one) => one.disabled)).toBe(true);
    expect(within(letter()!).queryAllByText("正在保存…").length > 0).toBe(name === "保存");
    expect(within(letter()!).queryByText(/没有选择文件/)).toBeNull();

    expect(outOfReach(estop())).toBe(false);
    await userEvent.click(estop());
    await waitFor(() => expect(client.getState().connection).toBe("stopped"));

    await waiting.finish(outcome);
    await waitFor(() => expect(locked()).toBe(false));
    expect(operations().some((one) => one.disabled)).toBe(false);
    expect(names()).toEqual(["get_snapshot", command]);
  });

  it("从岛上的物件列表打开目录，没有选文件时，焦点回到那个按钮", async () => {
    const made = vi.spyOn(EditorSession, "island");
    const waiting = pending();
    desktop(EMPTY, { open_catalog: waiting.reply });
    await begin();
    act(() => (made.mock.results[0]!.value as EditorSession).enterPlot(98, 86));
    await click("打开素材目录", editor());
    expect(locked()).toBe(true);
    expect(document.activeElement).toBe(document.body);
    await waiting.finish({ status: "cancelled" });
    expect(locked()).toBe(false);
    expect(editor().contains(document.activeElement)).toBe(true);
    expect(focused()).toBe("打开素材目录");
  });
});

describe("文件操作结束后的焦点", () => {
  /** 在岛上进到一个地块，物件列表里有「打开素材目录」。 */
  async function onPlot(reply: () => unknown) {
    const made = vi.spyOn(EditorSession, "island");
    desktop(EMPTY, { open_catalog: reply });
    await begin();
    act(() => (made.mock.results[0]!.value as EditorSession).enterPlot(98, 86));
    return within(editor()).getByRole("button", { name: "打开素材目录" });
  }

  it("等的时候已经去看别的了，不把焦点抢回岛上", async () => {
    const waiting = pending();
    await userEvent.click(await onPlot(waiting.reply));
    expect(document.activeElement).toBe(document.body);
    await openLetter("device");
    expect(letter()!.contains(document.activeElement)).toBe(true);
    await waiting.finish({ status: "cancelled" });
    expect(letter()!.contains(document.activeElement)).toBe(true);
  });

  it("自己早就离开了岛，从票签上打开文件，结束后焦点不会又回到岛上", async () => {
    const waiting = pending();
    const inside = await onPlot(waiting.reply);
    act(() => inside.focus());
    await click("打开素材目录", mark());
    await waiting.finish({ status: "cancelled" });
    expect(editor().contains(document.activeElement)).toBe(false);
  });
});

/** 模态框会连同急停一起挡住。记下每一次弹出。 */
function watchModals() {
  const popped = vi.fn<(how: string) => void>();
  for (const how of ["alert", "confirm", "prompt"]) vi.stubGlobal(how, () => popped(how));
  // jsdom 没有这两个方法。
  Object.assign(HTMLDialogElement.prototype, { show: () => popped("show"), showModal: () => popped("showModal") });
  return popped;
}

describe("新建规划", () => {
  it("填表、取消、询问到换上新规划，全程没有模态框，急停一直按得到", async () => {
    const popped = watchModals();
    const waiting = pending();
    const { names } = desktop(FURNITURE, { close_blueprint: waiting.reply });
    const client = await beginConnected();
    const stop = vi.spyOn(client, "emergencyStop");
    const check = async () => {
      expect(popped).not.toHaveBeenCalled();
      expect(document.querySelector("dialog[open], [aria-modal=true]")).toBeNull();
      expect(outOfReach(estop())).toBe(false);
      stop.mockClear();
      await userEvent.click(estop());
      expect(stop).toHaveBeenCalledTimes(1);
    };
    edit();
    let form = await openForm();
    await check();
    await click("取消", form);
    expect(within(letter()!).queryByRole("form")).toBeNull();
    expect(written().textContent).toBe("还没放东西，改动没保存");
    await check();

    form = await openForm();
    await userEvent.click(within(form).getByRole("radio", { name: /空白平台/ }));
    const sizes = () => within(form).getAllByRole<HTMLInputElement>("spinbutton");
    sizes().forEach((field, i) => fireEvent.change(field, { target: { value: [12, 5, 9][i] } }));
    await check();
    await click("新建", form);
    await check();
    // 返回之后接着填，刚才填的都在。
    await answer("返回");
    expect(focused()).toBe("新建");
    expect(sizes().map((field) => field.value)).toEqual(["12", "5", "9"]);
    await check();
    await click("新建", form);
    await answer("不保存");
    await waitFor(() => expect(names()).toEqual(["get_snapshot", "close_blueprint"]));
    await check();
    await waiting.finish(blank());
    expect(await within(editor()).findByText("范围 12×5×9")).toBeTruthy();
    expect(written().textContent).toBe("还没放东西");
    expect(within(letter()!).queryByRole("form")).toBeNull();
    await check();
  });

  it.each([
    ["填表", async () => {}, false],
    ["询问改动", () => click("新建"), true],
  ])("%s时按住 Esc 满一秒就急停，按住不放不会接着关掉别的", async (_, go, asked) => {
    desktop(FURNITURE);
    const client = await beginConnected();
    const stop = vi.spyOn(client, "emergencyStop");
    edit();
    await openForm();
    await go();
    expect(question() !== null).toBe(asked);
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    // 按住不放时，系统会接着发出重复的按键。
    const press = (repeat: boolean) => fireEvent.keyDown(document.activeElement!, { key: "Escape", repeat });
    const wait = (ms: number) => act(async () => vi.advanceTimersByTime(ms));
    press(false);
    for (let i = 0; i < 9; i++) {
      await wait(100);
      press(true);
    }
    await wait(99);
    expect(stop).not.toHaveBeenCalled();
    await wait(1);
    expect(stop).toHaveBeenCalledTimes(1);
    vi.useRealTimers();
    // 有询问时只收回询问，表单还在；没有时收起信纸。
    expect(question()).toBeNull();
    expect(screen.queryByRole("form") !== null).toBe(asked);
    expect(written().textContent).toBe("还没放东西，改动没保存");
  });

  it("先问没保存的改动，保存失败留在询问里，保存成功后才换上", async () => {
    let reply: unknown = refused("file_write_denied");
    const { names } = desktop(FURNITURE, { save_blueprint: () => reply, close_blueprint: blank });
    const made = vi.spyOn(EditorSession, "island");
    await begin();
    edit();
    await click("新建", await openForm());
    await answer("保存");
    expect(await within(question()!).findByText("没有写入权限")).toBeTruthy();
    expect(names()).not.toContain("close_blueprint");
    reply = SAVED;
    await answer("保存");
    expect(await within(editor()).findByText(/^地形是示意的/)).toBeTruthy();
    expect((made.mock.results.at(-1)!.value as EditorSession).state.plan.bounds.size).toEqual(vec(160, 64, 160));
    expect(names()).toEqual(["get_snapshot", "save_blueprint", "save_blueprint", "close_blueprint"]);
    expect(written().textContent).toBe("还没放东西");
    // 原来的蓝图已经放下。
    expect(ticket("plan").textContent).toContain("还没有保存成文件");
    expect(within(letter()!).queryByRole("button", { name: "平面图、材料和明细" })).toBeNull();
    expect(within(letter()!).getByRole("button", { name: "打开蓝图" })).toBeTruthy();
  });
});

describe("素材包", () => {
  it("互换、开关信纸、换蓝图之后都还在用，读取时带上编号，互换不用重新读取", async () => {
    const looks = {
      format: "pokoloom-asset-pack",
      format_version: "0.1",
      name: "贴图",
      assets: { [furniture.catalog.entries[0]!.assetKey]: { texture: "缺的.png" } },
    };
    const { calls } = desktop(FURNITURE, {
      open_asset_pack: () => 7,
      keep_asset_pack: () => undefined,
      read_asset_pack_file: ({ path }) => {
        if (path === "pack.json") return new TextEncoder().encode(JSON.stringify(looks)).buffer;
        throw "file_not_found";
      },
      open_blueprint: opened(GROUND),
    });
    const reads = () => calls.filter(([name]) => name === "read_asset_pack_file");
    const report = () => within(editor()).queryByText(/「贴图」有 1 项不可用/);
    await begin();
    await openLetter("plan");
    await click("选择素材包文件夹");
    await waitFor(() => expect(report()).toBeTruthy());
    expect(calls).toContainEqual(["keep_asset_pack", { pack: 7 }]);
    await closeLetter();
    const before = reads().length;
    await swap();
    await swap();
    expect(report()).toBeTruthy();
    expect(reads()).toHaveLength(before);

    await click("知道了", editor());
    await openLetter("plan");
    expect(await within(letter()!).findByText(/提供贴图和模型，在岛上显示/)).toBeTruthy();
    await click("换一份蓝图");
    await waitFor(() => expect(report()).toBeTruthy());
    expect(written().textContent).toContain("100 件");
    expect(reads().every(([, args]) => args.pack === 7)).toBe(true);
  });

  it("打不开时说明原因，错误码只收在折起来的技术信息里", async () => {
    desktop(FURNITURE, {
      open_asset_pack: () => {
        throw "pack_not_readable";
      },
    });
    await begin();
    await openLetter("plan");
    await click("选择素材包文件夹");
    await within(letter()!).findByText("素材包文件夹打不开");
    const page = document.body.cloneNode(true) as HTMLElement;
    for (const folded of page.querySelectorAll("details:not([open])")) folded.remove();
    expect(page.textContent).toContain("确认文件夹还在、有读取权限，再选一次。");
    expect(page.textContent).not.toContain("pack_not_readable");
  });
});

describe("小图和票签", () => {
  it("岛缩成小图时不响应快捷键，里面的东西都点不到，换回来接着用", async () => {
    desktop(FURNITURE);
    await begin();
    act(() => within(editor()).getByRole("application").focus());
    await swap();
    expect(lead()).toBe("game");
    const card = find('[data-card="island"]');
    const [flip, tuck] = within(card).getAllByRole("button", { name: /做主角|的小图/ });
    expect(reachable().filter((one) => card.contains(one))).toEqual([flip, tuck]);
    const chosen = () => [...editor().querySelectorAll("[aria-pressed=true]")].map((one) => one.textContent);
    const before = chosen();
    // 全选、删除、旋转、换层、换工具、取消。
    await userEvent.keyboard("{Control>}a{/Control}{Delete}r{PageUp}x{Escape}");
    expect(chosen()).toEqual(before);
    expect(written().textContent).toBe("4 件，都还在纸上");
    await userEvent.click(flip!);
    expect(lead()).toBe("island");
    await userEvent.keyboard("{Control>}a{/Control}{Delete}");
    expect(written().textContent).toBe("还没放东西，改动没保存");
  });

  it("俯瞰全岛时票签写全名，去建造或看游戏时缩小，仍写着状态，也打得开信纸", async () => {
    const made = vi.spyOn(EditorSession, "island");
    desktop(blank());
    await begin();
    const session = made.mock.results.at(-1)!.value as EditorSession;
    const small = () => find(".pl-app-desk").dataset.small !== undefined;
    const names = () => (["plan", "picture", "device"] as const).map((id) => ticket(id).querySelector("b")!.textContent);
    expect(small()).toBe(false);
    expect(names()).toEqual(["我的岛", "游戏画面", "输入设备"]);
    const check = async (state: string) => {
      expect(small()).toBe(true);
      expect(names()).toEqual(["蓝图", "画面", "设备"]);
      for (const [id, text, title] of [
        ["plan", state, "我的岛"],
        ["picture", "未连接", "游戏画面"],
        ["device", "未连接", "输入设备"],
      ] as const) {
        expect(ticket(id).textContent).toContain(text);
        await openLetter(id);
        expect(heading()).toBe(title);
      }
      await closeLetter();
    };
    // 没有三维画面，点不到岛上，直接让会话进地块。
    act(() => session.enterPlot(98, 86));
    await check("还没有保存成文件");
    act(() => {
      session.choose("blk_brick");
      session.hover(vec(98, 6, 86));
      session.apply();
      session.leavePlot();
    });
    expect(small()).toBe(false);
    expect(ticket("plan").textContent).toBe("1件我的岛改动没保存");
    await swap();
    await check("改动没保存");
  });

  it("邮戳上的时间是这次真的存下来的时间；从文件里打开的，不说是什么时候存的", async () => {
    // 示意小岛上的规划。在平台上时票签一直是小的，邮戳上只写得下「已存」。
    const plan = EditorSession.island(readCatalog(catalogFile as never)).exportBlueprint();
    const file = snapshot(furniture, JSON.parse(plan));
    desktop(file, { save_blueprint: () => SAVED, open_blueprint: opened(file) });
    await begin();
    // 时间是画出来的数字，读不出字；上下两行说的是什么，看得出来。
    expect(mark().textContent).toBe("已保存蓝图成文件");
    await openLetter("plan");
    await click("保存");
    await waitFor(() => expect(mark().textContent).toBe("蓝图已保存"));
    expect(mark().querySelector(".pl-postmark-band path")).not.toBeNull();
    await click("换一份蓝图");
    await waitFor(() => expect(mark().textContent).toBe("已保存蓝图成文件"));
  });

  it("在岛上每放一件，蓝图票签上的件数就加一，不只是第一件", async () => {
    const made = vi.spyOn(EditorSession, "island");
    desktop(blank());
    await begin();
    const session = made.mock.results.at(-1)!.value as EditorSession;
    act(() => session.enterPlot(98, 86));
    act(() => session.choose("blk_brick"));
    const counts = [97, 98, 99].map((x) => {
      act(() => session.hover(vec(x, 6, 86)));
      act(() => void session.apply());
      return ticket("plan").textContent!.match(/\d+件/)?.[0];
    });
    expect(counts).toEqual(["1件", "2件", "3件"]);
  });

  it("邮戳上盖的是这一次保存的时刻，不是上一次的", async () => {
    const made = vi.spyOn(EditorSession, "island");
    vi.useFakeTimers({ toFake: ["Date"] });
    try {
      desktop(blank(), { save_blueprint: () => SAVED });
      await begin();
      const session = made.mock.results.at(-1)!.value as EditorSession;
      const save = async (time: string) => {
        vi.setSystemTime(new Date(`2026-01-02T${time}:00`));
        await click("保存蓝图", mark());
        await waitFor(() => expect(mark().textContent).toContain("已保存"));
        // 时刻是画出来的数字，不是文字，只能比较画得一样不一样。
        return mark().querySelector(".pl-postmark-band")!.innerHTML;
      };
      act(() => {
        session.enterPlot(98, 86);
        session.choose("blk_brick");
        session.hover(vec(98, 6, 86));
        session.apply();
        session.leavePlot();
      });
      const first = await save("09:30");
      act(() => session.undo());
      expect(await save("21:45")).not.toBe(first);
    } finally {
      vi.useRealTimers();
    }
  });

  it("蓝图票签跟着编辑走：改了就能保存，保存时写着正在保存，存好盖上邮戳", async () => {
    const waiting = pending();
    desktop(FURNITURE, { save_blueprint: waiting.reply });
    await begin();
    expect(ticket("plan").textContent).toBe("4件蓝图没有发现错误");
    expect(mark().textContent).toBe("已存");
    edit();
    expect(ticket("plan").textContent).toBe("0件蓝图改动没保存");
    await click("保存蓝图", mark());
    expect(mark().textContent).toBe("正在保存");
    expect(within(mark()).queryByRole("button")).toBeNull();
    await waiting.finish(SAVED);
    expect(mark().textContent).toBe("已存");
    expect(ticket("plan").textContent).toBe("0件蓝图没有发现错误");
    await click("撤销", editor());
    expect(ticket("plan").textContent).toBe("4件蓝图改动没保存");
    expect(within(mark()).getByRole("button", { name: "保存蓝图" })).toBeTruthy();
  });
});
