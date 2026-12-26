import { GamepadSession } from "@pokoloom/virtual-gamepad";
import { EditorSession } from "@pokoloom/island-editor/core";
import type { ControllerClient } from "@pokoloom/virtual-gamepad";
import { MockControllerClient } from "@pokoloom/virtual-gamepad/mock";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "./App";
import catalogFile from "../../../tools/catalog/samples/catalog.sample.json";
import furnitureFile from "../../../examples/blueprint_rotating_furniture.json";
import groundFile from "../../../examples/blueprint_m1_ground_10x10.json";
import { CaptureController, DeviceController } from "./api";
import type { BlueprintView, Snapshot, Workspace } from "./api";
// 由 Rust 测试生成，见 src-tauri/tests/workspace.rs 与 src-tauri/tests/gamepad.rs。
import broken from "./api/fixtures/broken-blueprint.json";
import furniture from "./api/fixtures/furniture.json";
import gamepadViews from "./api/fixtures/gamepad.json";
import ground from "./api/fixtures/ground.json";
import mismatched from "./api/fixtures/mismatched-blueprint.json";
import unchecked from "./api/fixtures/unchecked.json";
import { ROUTES, href } from "./routes";

const GROUND = snapshot(ground, groundFile);
const FURNITURE = snapshot(furniture, furnitureFile);
const EMPTY = snapshot({ catalog: null, blueprint: null }, null);
EMPTY.editor.catalog = null;

/** Rust 端返回的内容：界面数据来自生成的样例，编辑器数据取自仓库里的同一份文件。 */
function snapshot(workspace: unknown, blueprint: unknown): Snapshot {
  return { workspace: workspace as Workspace, editor: { catalog: catalogFile, blueprint } } as Snapshot;
}
const withPlan = (plan: unknown): Snapshot => snapshot({ ...furniture, blueprint: plan }, furnitureFile);

type Reply = (args: Record<string, unknown>) => unknown;
/** 假装运行在桌面软件里：只替换进程间通信，其余都是真实代码。 */
function desktop(start: Snapshot, replies: Record<string, Reply> = {}) {
  vi.stubGlobal("isTauri", true);
  const calls: [string, Record<string, unknown>][] = [];
  let epoch = 0;
  mockIPC((command, args) => {
    const known = args as Record<string, unknown>;
    calls.push([command, known]);
    if (command === "get_snapshot") return start;
    if (command === "begin_close_session") return replies[command]?.(known) ?? ++epoch;
    if (command === "set_unsaved") return replies[command]?.(known) ?? undefined;
    if (command === "gamepad_attach" && !replies[command]) return { state: gamepadViews.idle, attachment: null };
    if (command === "capture_state" && !replies[command]) {
      return { version: 0, generation: 0, phase: "idle", source: null, error: null, unreleased: false };
    }
    if (command === "capture_sources" && !replies[command]) return [];
    if (command === "gamepad_begin_modal" && !replies[command]) return 1;
    if (command === "gamepad_end_modal" && !replies[command]) return undefined;
    if (command === "plugin:event|listen") return 1;
    if (command === "plugin:event|unlisten") return undefined;
    const reply = replies[command];
    if (!reply) throw new Error(`没有预期的命令 ${command}`);
    return reply(known);
  }, { shouldMockEvents: true });
  return {
    calls,
    names: () =>
      calls
        .map(([name]) => name)
        .filter(
          (n) =>
            n !== "set_unsaved" &&
            n !== "begin_close_session" &&
            !n.startsWith("gamepad_") &&
            !n.startsWith("capture_") &&
            !n.startsWith("plugin:event"),
        ),
  };
}

let gamepad: GamepadSession;
const start = (client: ControllerClient = new DeviceController()) => {
  gamepad = new GamepadSession(client);
  const devices = client instanceof DeviceController ? client : undefined;
  return render(<App gamepad={gamepad} devices={devices} capture={new CaptureController()} />);
};
async function show(route: string, client?: ControllerClient) {
  location.hash = `#/${route}`;
  start(client);
  // 等启动时的内容恢复完成。
  await waitFor(() => {
    const buttons = screen.queryAllByRole<HTMLButtonElement>("button", { name: /^(打开|换一份)/ });
    expect(buttons.every((b) => !b.disabled)).toBe(true);
  });
}
const goto = async (route: string, title: string) => {
  location.hash = `#/${route}`;
  await screen.findByRole("heading", { level: 1, name: title });
};

beforeEach(() => {
  vi.stubGlobal("scrollTo", () => {});
  vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
  localStorage.clear();
  // jsdom 没有 WebGL。
  vi.spyOn(console, "error").mockImplementation(() => {});
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
});
afterEach(() => {
  cleanup();
  gamepad.dispose();
  clearMocks();
  vi.unstubAllGlobals();
});

describe("外壳", () => {
  it.each(ROUTES.map((r) => [r.title, r.id] as const))("%s：设备未连接，急停不可用", async (title, id) => {
    location.hash = href(id);
    start();
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe(title);
    expect(screen.getByRole("link", { current: "page" }).textContent).toBe(title);
    const stop = screen.getByRole<HTMLButtonElement>("button", { name: /急停/ });
    expect(stop.disabled).toBe(true);
    expect(stop.textContent).toContain("未连接");
    expect(within(screen.getByLabelText("设备状态")).getAllByText("未连接")).toHaveLength(2);
  });

  it("未知地址回到首页，换页后焦点落在标题", async () => {
    location.hash = "#/nowhere";
    start();
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("首页");
    location.hash = "#/build";
    const heading = await screen.findByRole("heading", { level: 1, name: "自动建造" });
    await waitFor(() => expect(document.activeElement).toBe(heading));
  });

  it("主题写到根节点并记住选择", async () => {
    location.hash = "#/settings";
    start();
    expect(document.documentElement.dataset.theme).toBe("dark");
    await userEvent.click(screen.getByRole("radio", { name: "浅色" }));
    expect(document.documentElement.dataset.theme).toBe("light");
    cleanup();
    start();
    expect(screen.getByRole<HTMLInputElement>("radio", { name: "浅色" }).checked).toBe(true);
  });
});

describe("打开文件", () => {
  it("浏览器中禁用并说明原因", () => {
    location.hash = "#/blueprints";
    start();
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "打开蓝图" }).disabled).toBe(true);
    expect(screen.getByText(/需要桌面软件/)).toBeTruthy();
  });

  it("成功后显示材料数量和校验结论", async () => {
    const { names } = desktop(EMPTY, { open_blueprint: () => ({ status: "opened", snapshot: GROUND }) });
    await show("blueprints");
    await userEvent.click(screen.getByRole("button", { name: "打开蓝图" }));
    expect(await screen.findByText("没有发现错误")).toBeTruthy();
    expect(screen.getByText(/不能用于实机施工/)).toBeTruthy();
    expect(screen.getByRole("row", { name: /blk_brick 100$/ })).toBeTruthy();
    expect(names().at(-1)).toBe("open_blueprint");
  });

  it("失败时说明原因，并保留原来的内容", async () => {
    desktop(FURNITURE, {
      open_blueprint: () => ({
        status: "failed",
        failure: { fileName: "坏文件.json", code: "invalid_json", detail: "$" },
      }),
    });
    await show("blueprints");
    await userEvent.click(screen.getByRole("button", { name: "换一份蓝图" }));
    expect(await screen.findByText("不是有效的 JSON 文件")).toBeTruthy();
    expect(screen.getByText("坏文件.json")).toBeTruthy();
    expect(screen.getByText("材料数量")).toBeTruthy();
    expect(screen.getAllByText(furniture.blueprint.fileName).length).toBeGreaterThan(1);
  });

  it("取消时保留内容，后端出错后可以重试", async () => {
    let crash = false;
    desktop(FURNITURE, {
      open_catalog: () => {
        if (crash) throw new Error("boom");
        return { status: "cancelled" };
      },
    });
    await show("materials");
    const button = screen.getByRole<HTMLButtonElement>("button", { name: "换一份素材目录" });
    await userEvent.click(button);
    expect(await screen.findByText(/没有选择文件/)).toBeTruthy();
    crash = true;
    await userEvent.click(button);
    expect(await screen.findByText("桌面后端没有响应")).toBeTruthy();
    expect(button.disabled).toBe(false);
    expect(screen.getByRole("region", { name: "素材条目" })).toBeTruthy();
  });

  it("对话框打开期间不能再开一个", async () => {
    let finish!: (outcome: unknown) => void;
    const { names } = desktop(EMPTY, { open_blueprint: () => new Promise((resolve) => (finish = resolve)) });
    await show("home");
    await userEvent.click(screen.getByRole("button", { name: "打开蓝图" }));
    const other = screen.getByRole<HTMLButtonElement>("button", { name: "打开素材目录" });
    expect(other.disabled).toBe(true);
    await userEvent.click(other);
    expect(names()).toEqual(["get_snapshot", "open_blueprint"]);
    finish({ status: "cancelled" });
    await waitFor(() => expect(other.disabled).toBe(false));
  });
});

describe("校验结果", () => {
  it("列出全部错误的中文说明和位置", async () => {
    desktop(withPlan(broken));
    await show("blueprints");
    const { check } = broken as unknown as BlueprintView;
    if (check.state !== "checked") throw new Error("样例应已校验");
    expect(check.errorCount).toBeGreaterThan(2);
    expect(screen.getByText(`发现 ${check.errorCount} 处错误`)).toBeTruthy();
    expect(screen.getByText("两处占用同一格")).toBeTruthy();
    expect(screen.getByText("素材目录里没有这个物件")).toBeTruthy();
    expect(screen.getByText("物件 1，涂装 1")).toBeTruthy();
    expect(screen.queryByText(/未收录/)).toBeNull();
    expect(screen.getByText(/数量仅供参考/)).toBeTruthy();
    expect(screen.queryByText("没有发现错误")).toBeNull();
  });

  it("目录不匹配或未打开时，不说没有错误", async () => {
    desktop(withPlan(mismatched));
    await show("blueprints");
    expect(screen.getByText("未完整校验")).toBeTruthy();
    expect(screen.queryByText("没有发现错误")).toBeNull();
    expect(screen.getAllByText("未知").length).toBe(4);
    cleanup();

    desktop(snapshot(unchecked, null));
    await show("blueprints");
    expect(screen.getByText("尚未校验")).toBeTruthy();
    expect(screen.queryByText("没有发现错误")).toBeNull();
    expect(screen.getByRole("button", { name: "打开素材目录" })).toBeTruthy();
  });

  it("极大的数量不丢精度，极大的范围能画出来", async () => {
    const plan = structuredClone(ground.blueprint) as unknown as BlueprintView;
    plan.materials[0]!.quantity = "79228162458924105385300197375";
    plan.bounds.size = [4294967295, 4294967295, 1];
    plan.parts[0]!.size = [4294967295, 4294967295, 1];
    desktop(withPlan(plan));
    await show("blueprints");
    expect(screen.getByText("79,228,162,458,924,105,385,300,197,375")).toBeTruthy();
    expect(screen.getByRole("img", { name: /第 0 层/ })).toBeTruthy();
  });

  it("按高度分层显示", async () => {
    const plan = structuredClone(furniture.blueprint) as unknown as BlueprintView;
    plan.bounds.size[1] = 3;
    plan.parts[0]!.min[1] = 2;
    desktop(withPlan(plan));
    await show("blueprints");
    expect(screen.getByRole("img", { name: "第 0 层平面图，本层有 3 处摆放" })).toBeTruthy();
    fireEvent.change(screen.getByRole("slider", { name: "高度层 y" }), { target: { value: "2" } });
    expect(screen.getByRole("img", { name: "第 2 层平面图，本层有 1 处摆放" })).toBeTruthy();
  });
});

it("按名称或标识查找素材", async () => {
  desktop(FURNITURE);
  await show("materials");
  const total = furniture.catalog.entries.length;
  expect(screen.getByText(`${total} 个结果`)).toBeTruthy();
  await userEvent.type(screen.getByRole("searchbox"), "FURN_bench");
  expect(screen.getByText("1 个结果")).toBeTruthy();
  await userEvent.type(screen.getByRole("searchbox"), "不存在");
  expect(screen.getByText(/没有符合条件/)).toBeTruthy();
});

describe("岛屿沙盘", () => {
  const editor = () => document.querySelector(".pl-island")!;
  const pieces = () => editor().querySelector(".pl-status")!.textContent;
  const dialog = () => screen.queryByRole("dialog", { name: "沙盘里有没保存的改动" });
  /** 删掉全部四张长椅，留下未保存的改动。 */
  async function edit() {
    await waitFor(() => expect(editor()).toBeTruthy());
    fireEvent.keyDown(editor(), { key: "a", ctrlKey: true });
    fireEvent.keyDown(editor(), { key: "Delete" });
    expect(pieces()).toContain("0 个物件");
    expect(screen.getByText("有未保存的改动")).toBeTruthy();
  }
  const click = (name: string) => userEvent.click(screen.getByRole("button", { name }));
  const opened = (next: Snapshot) => () => ({ status: "opened", snapshot: next });

  it("切页后计划、改动和撤销记录都还在，并同步未保存状态", async () => {
    const { calls } = desktop(FURNITURE);
    await show("island");
    await edit();
    expect(calls.at(-1)).toEqual(["set_unsaved", { epoch: 1, revision: expect.any(Number), unsaved: true }]);
    await goto("blueprints", "蓝图仓库");
    expect(screen.getByText(/保存后会更新/)).toBeTruthy();
    await goto("island", "岛屿沙盘");
    expect(pieces()).toContain("0 个物件");
    await click("撤销");
    expect(pieces()).toContain("4 个物件");
  });

  it("未保存状态 IPC 失败会重试并显示保守提示", async () => {
    let attempts = 0;
    desktop(FURNITURE, {
      set_unsaved: () => { attempts += 1; throw new Error("断开"); },
      mark_unsaved_sync_unknown: () => undefined,
    });
    await show("island");
    await edit();
    await waitFor(() => expect(attempts).toBeGreaterThanOrEqual(3), { timeout: 3000 });
    await waitFor(() => expect(screen.getByText(/未保存状态同步失败/)).toBeTruthy());
  });

  it("在任何页面打开的内容，沙盘和其他页面都是同一份", async () => {
    desktop(FURNITURE, { open_blueprint: opened(GROUND) });
    await show("blueprints");
    await click("换一份蓝图");
    await goto("island", "岛屿沙盘");
    expect(screen.getByText("blueprint_m1_ground_10x10.json")).toBeTruthy();
    await waitFor(() => expect(pieces()).toContain("100 个物件，范围 10×1×10"));
  });

  it.each([
    ["换目录", "materials", "素材与背包", "换一份素材目录", "open_catalog"],
    ["换蓝图", "blueprints", "蓝图仓库", "换一份蓝图", "open_blueprint"],
  ])("%s前先问未保存的改动，返回时什么都不变", async (_, route, title, button, command) => {
    const { names } = desktop(FURNITURE, { [command]: opened(GROUND) });
    await show("island");
    await edit();
    await goto(route, title);
    await click(button);
    expect(dialog()).toBeTruthy();
    // 顶栏的急停不能跟着页面一起被禁用。
    expect(screen.getByRole("main").hasAttribute("inert")).toBe(true);
    expect(screen.getByRole("button", { name: /急停/ }).closest("[inert]")).toBeNull();
    expect(screen.getByRole("alert").closest("[inert]")).toBeNull();
    await userEvent.keyboard("{Escape}");
    expect(dialog()).toBeNull();
    expect(document.activeElement).toBe(screen.getByRole("button", { name: button }));
    expect(names()).toEqual(["get_snapshot"]);
    await click(button);
    await click("不保存");
    expect(names()).toEqual(["get_snapshot", command]);
    await goto("island", "岛屿沙盘");
    await waitFor(() => expect(pieces()).toContain("100 个物件"));
    expect(screen.queryByText("有未保存的改动")).toBeNull();
  });

  it("选了不保存但取消选文件时，改动仍在", async () => {
    desktop(FURNITURE, { open_blueprint: () => ({ status: "cancelled" }) });
    await show("island");
    await edit();
    await click("打开");
    await click("不保存");
    await waitFor(() => expect(dialog()).toBeNull());
    expect(pieces()).toContain("0 个物件");
    expect(screen.getByText("有未保存的改动")).toBeTruthy();
  });

  it("新建前询问，保存失败留在提示里，保存成功后才继续", async () => {
    let denied = true;
    const failure = { fileName: "计划.json", code: "file_write_denied", detail: "os error 5" };
    const { names } = desktop(FURNITURE, {
      save_blueprint: () =>
        denied ? { status: "failed", failure } : { status: "saved", workspace: GROUND.workspace },
      close_blueprint: () => snapshot({ ...furniture, blueprint: null }, null),
    });
    await show("island");
    await edit();
    fireEvent.submit(document.querySelector(".pl-dialog form")!);
    await waitFor(() => expect(dialog()).toBeTruthy());
    const save = () => userEvent.click(within(dialog()!).getByRole("button", { name: "保存" }));
    await save();
    expect(await within(dialog()!).findByText("没有写入权限")).toBeTruthy();
    expect(names()).not.toContain("close_blueprint");
    denied = false;
    await save();
    await screen.findByText("新规划");
    expect(names().slice(-2)).toEqual(["save_blueprint", "close_blueprint"]);
    expect(pieces()).toContain("24×8×24");
    await goto("blueprints", "蓝图仓库");
    expect(screen.getByText(/还没有打开蓝图/)).toBeTruthy();
  });

  it("保存后清除未保存标记，蓝图仓库显示保存的内容", async () => {
    const exportSpy = vi.spyOn(EditorSession.prototype, "exportBlueprint");
    const { calls } = desktop(FURNITURE, {
      save_blueprint: ({ text }) => {
        const submitted = JSON.parse(String(text)) as { entities: unknown[]; fills: unknown[]; zones: unknown[] };
        const saved = structuredClone(furniture) as unknown as Workspace;
        saved.blueprint!.fileName = "改过的.json";
        saved.blueprint!.entityCount = submitted.entities.length;
        saved.blueprint!.fillCount = submitted.fills.length;
        saved.blueprint!.zoneCount = submitted.zones.length;
        saved.blueprint!.materialCount = 0;
        saved.blueprint!.materials = [];
        return { status: "saved", workspace: saved };
      },
    });
    await show("island");
    await edit();
    await click("保存");
    await screen.findByText("改过的.json");
    expect(screen.getByText("已保存")).toBeTruthy();
    const sent = calls.find(([name]) => name === "save_blueprint")![1].text as string;
    expect(JSON.parse(sent)).toMatchObject({ entities: [], catalog_ref: furnitureFile.catalog_ref });
    expect(exportSpy).toHaveBeenCalledTimes(1);
    expect(calls.at(-1)).toEqual(["set_unsaved", { epoch: 1, revision: expect.any(Number), unsaved: false }]);
    // 编辑会话没有更换，撤销记录还在。
    await click("撤销");
    expect(pieces()).toContain("4 个物件");
    await goto("blueprints", "蓝图仓库");
    expect(screen.getByText("这份蓝图没有要摆放的物件。")).toBeTruthy();
  });

  it.each([
    ["失败", { status: "failed", failure: { fileName: "a.json", code: "disk_full", detail: "" } }, /磁盘空间不足/],
    ["取消", { status: "cancelled" }, null],
  ])("保存%s时改动和标记都保留", async (_, outcome, text) => {
    desktop(FURNITURE, { save_blueprint: () => outcome });
    await show("island");
    await edit();
    await click("保存");
    if (text) expect(await screen.findByText(text)).toBeTruthy();
    expect(screen.getByText("有未保存的改动")).toBeTruthy();
    expect(pieces()).toContain("0 个物件");
  });

  /** 还没有结果的后端调用，由测试决定何时完成。 */
  function pending() {
    let finish!: (value: unknown) => void;
    const result = new Promise((resolve) => {
      finish = resolve;
    });
    return { reply: () => result, finish: (value: unknown) => act(async () => finish(value)) };
  }
  const blank = () => snapshot({ ...furniture, blueprint: null }, null);

  it.each([
    ["保存", "save_blueprint", { status: "saved", workspace: furniture }],
    ["打开", "open_blueprint", { status: "cancelled" }],
    ["素材包", "open_asset_pack", null],
    ["新建", "close_blueprint", blank()],
  ])("%s期间编辑器和其他文件操作停用，急停照常", async (name, command, outcome) => {
    const waiting = pending();
    const { names } = desktop(FURNITURE, { [command]: waiting.reply });
    const client = new MockControllerClient();
    await show("gamepad", client);
    await click("连接");
    await goto("island", "岛屿沙盘");
    await waitFor(() => expect(editor()).toBeTruthy());
    const start = () =>
      name === "新建"
        ? fireEvent.submit(document.querySelector(".pl-dialog form")!)
        : fireEvent.click(screen.getByRole("button", { name }));
    const locked = () => editor().closest("[inert]") !== null;
    expect(locked()).toBe(false);
    start();
    await waitFor(() => expect(names()).toContain(command));
    expect(locked()).toBe(true);
    expect(screen.queryByText("正在保存…") !== null).toBe(name === "保存");
    // 界面停用之前的连续点击也只执行一次。
    start();
    fireEvent.click(screen.getByRole("button", { name: "打开" }));
    await goto("blueprints", "蓝图仓库");
    const openers = screen.getAllByRole<HTMLButtonElement>("button", { name: /^(打开|换一份|正在)/ });
    expect(openers.length).toBeGreaterThan(0);
    expect(openers.every((b) => b.disabled)).toBe(true);
    expect(screen.queryByText(/没有选择文件/)).toBeNull();
    expect(names().filter((n) => n !== "get_snapshot")).toEqual([command]);

    const stop = screen.getByRole<HTMLButtonElement>("button", { name: /急停/ });
    expect(stop.disabled || stop.closest("[inert]") !== null).toBe(false);
    fireEvent.click(stop);
    await waitFor(() => expect(client.getState().connection).toBe("stopped"));

    await waiting.finish(outcome);
    await goto("island", "岛屿沙盘");
    await waitFor(() => expect(locked()).toBe(false));
  });

  it("等待保存期间的改动仍算未保存", async () => {
    const waiting = pending();
    desktop(FURNITURE, { save_blueprint: waiting.reply });
    await show("island");
    await edit();
    await click("保存");
    // 界面此时已停用，直接派发按键模拟漏进来的改动。
    fireEvent.keyDown(editor(), { key: "z", ctrlKey: true });
    fireEvent.keyDown(editor(), { key: "r" });
    fireEvent.keyDown(editor(), { key: "y", ctrlKey: true });
    await waiting.finish({ status: "saved", workspace: furniture });
    expect(await screen.findByText("有未保存的改动")).toBeTruthy();
  });

  it("只在有未保存的改动时拦住刷新", async () => {
    const leaves = () => fireEvent(window, new Event("beforeunload", { cancelable: true }));
    desktop(FURNITURE, { save_blueprint: () => ({ status: "saved", workspace: furniture }) });
    await show("island");
    expect(leaves()).toBe(true);
    await edit();
    expect(leaves()).toBe(false);
    await click("保存");
    await screen.findByText("已保存");
    expect(leaves()).toBe(true);
  });

  it("素材包打不开时说明原因，不显示错误码", async () => {
    desktop(FURNITURE, {
      open_asset_pack: () => {
        throw "pack_not_readable";
      },
    });
    await show("island");
    await waitFor(() => expect(editor()).toBeTruthy());
    await click("素材包");
    expect(await screen.findByText(/素材包文件夹打不开/)).toBeTruthy();
    expect(document.body.textContent).not.toContain("pack_not_readable");
  });

  it("弹出新建对话框前持有后端模态封锁，关闭后释放，拒绝时不弹出", async () => {
    const steps: string[] = [];
    let allow: "ok" | "unreleased" | "occupied" = "unreleased";
    HTMLDialogElement.prototype.showModal = () => void steps.push("dialog");
    desktop(FURNITURE, {
      gamepad_begin_modal: () => {
        steps.push("begin");
        if (allow === "unreleased") throw "input_not_released";
        if (allow === "occupied") throw "device_occupied";
        return 7;
      },
      gamepad_end_modal: ({ id }) => {
        steps.push(`end:${String(id)}`);
      },
    });
    await show("island");
    await waitFor(() => expect(editor()).toBeTruthy());

    await click("新建");
    expect(await screen.findByText(/没能确认按键已松开/)).toBeTruthy();
    expect(steps).toEqual(["begin"]);

    allow = "occupied";
    await click("新建");
    expect(await screen.findByText(/自动施工正在使用设备/)).toBeTruthy();
    expect(steps).toEqual(["begin", "begin"]);

    allow = "ok";
    await click("新建");
    await waitFor(() => expect(steps).toEqual(["begin", "begin", "begin", "dialog"]));
    // 对话框打开期间未提前释放；关闭后才调用 gamepad_end_modal。
    fireEvent(document.querySelector(".pl-dialog")!, new Event("close"));
    await waitFor(() => expect(steps).toEqual(["begin", "begin", "begin", "dialog", "end:7"]));
  });

  it("目录不匹配时说明原因，蓝图仓库仍可查看", async () => {
    const file = { ...furnitureFile, catalog_ref: { ...furnitureFile.catalog_ref, catalog_version: "2.0.0" } };
    const { names } = desktop(snapshot({ ...furniture, blueprint: mismatched }, file), {
      close_blueprint: () => snapshot({ ...furniture, blueprint: null }, null),
    });
    await show("island");
    expect(screen.getByText("这份蓝图不能在沙盘里编辑")).toBeTruthy();
    expect(screen.getByText(/2\.0\.0，与当前目录/)).toBeTruthy();
    await goto("blueprints", "蓝图仓库");
    expect(screen.getByText("材料数量")).toBeTruthy();
    await goto("island", "岛屿沙盘");
    await click("新建空白规划");
    await waitFor(() => expect(pieces()).toContain("24×8×24"));
    expect(names().at(-1)).toBe("close_blueprint");
  });

  it("没有素材目录时引导先打开", async () => {
    desktop(EMPTY);
    await show("island");
    expect(screen.getByText(/先打开素材目录/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "打开素材目录" })).toBeTruthy();
  });

  it("素材包切页后仍在，读取时带上编号", async () => {
    const { calls } = desktop(FURNITURE, {
      open_asset_pack: () => 7,
      read_asset_pack_file: () => {
        throw "file_not_found";
      },
    });
    await show("island");
    await waitFor(() => expect(editor()).toBeTruthy());
    await click("素材包");
    expect(await screen.findByText(/文件夹里没有 pack\.json/)).toBeTruthy();
    const reads = () => calls.filter(([name]) => name === "read_asset_pack_file");
    expect(reads()).toEqual([["read_asset_pack_file", { pack: 7, path: "pack.json" }]]);
    await goto("home", "首页");
    await goto("island", "岛屿沙盘");
    await waitFor(() => expect(reads()).toHaveLength(2));
  });
});

describe("输入设备", () => {
  const stop = () => screen.getByRole<HTMLButtonElement>("button", { name: /急停/ });

  it("浏览器里不能连接，也不冒充模拟设备", () => {
    location.hash = "#/gamepad";
    start();
    expect(screen.getByText(/连接设备需要桌面软件/)).toBeTruthy();
    expect(screen.queryByLabelText("设备类型")).toBeNull();
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "连接" }).disabled).toBe(true);
    expect(screen.queryByText(/模拟设备/)).toBeNull();
  });

  it("切页不断开会话，任何页面都能急停并看到如实的结果", async () => {
    const client = new MockControllerClient();
    client.faults.stop = "unconfirmed";
    await show("gamepad", client);
    await userEvent.click(screen.getByRole("button", { name: "连接" }));
    await waitFor(() => expect(stop().disabled).toBe(false));
    await goto("materials", "素材与背包");
    expect(client.getState().connection).toBe("connected");
    expect(within(screen.getByLabelText("设备状态")).getByText(/已连接.*模拟设备/)).toBeTruthy();
    await userEvent.click(stop());
    expect((await screen.findByRole("alert")).textContent).toContain("无法确认是否松键");
    expect(client.getState().connection).toBe("stopped");
    await goto("gamepad", "虚拟手柄");
    expect(screen.getAllByText(/无法确认是否松键/)).toHaveLength(1);
    expect(screen.getAllByRole("button", { name: /急停/ })).toHaveLength(1);
  });
});
