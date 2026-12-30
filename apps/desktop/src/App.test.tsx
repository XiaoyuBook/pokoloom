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
import { CaptureController, DeviceController, PadController } from "./api";
import type { BlueprintView, Snapshot, Workspace } from "./api";
// 由 Rust 测试生成，见 src-tauri/tests/workspace.rs 与 src-tauri/tests/gamepad.rs。
import broken from "./api/fixtures/broken-blueprint.json";
import furniture from "./api/fixtures/furniture.json";
import gamepadViews from "./api/fixtures/gamepad.json";
import ground from "./api/fixtures/ground.json";
import mismatched from "./api/fixtures/mismatched-blueprint.json";
import padViews from "./api/fixtures/pad.json";
import unchecked from "./api/fixtures/unchecked.json";
import { ROUTES, href } from "./routes";
import presetFile from "../../../crates/island_map/tests/data/base.json?raw";
import mineFile from "../../../crates/island_map/tests/data/mine.json?raw";

// 随软件发布的默认岛会随扫描进度更换，测试里另给一份，不受它影响。
const shipped = vi.hoisted(() => ({ load: async (): Promise<string | null> => null }));
vi.mock("./preset", () => ({ loadPreset: () => shipped.load() }));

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
    if (command === "get_snapshot" && !replies[command]) return start;
    if (command === "restore_recent" && !replies[command]) return { catalog: false, pack: null, problems: [] };
    if (command === "read_my_island" && !replies[command]) return { status: "loaded", island: null, added: null };
    if (command === "begin_close_session") return replies[command]?.(known) ?? ++epoch;
    if (command === "set_unsaved") return replies[command]?.(known) ?? undefined;
    if (command === "gamepad_state" && !replies[command]) return gamepadViews.idle;
    if (command === "pad_state" && !replies[command]) return padViews.closed;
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
  const quiet = ["read_my_island", "set_unsaved", "begin_close_session", "restore_recent"];
  const files = (name: string) =>
    !quiet.includes(name) && !/^(gamepad|pad|capture)_/.test(name) && !name.startsWith("plugin:event");
  return { calls, names: () => calls.map(([name]) => name).filter(files) };
}

let gamepad: GamepadSession;
const start = (client: ControllerClient = new DeviceController()) => {
  gamepad = new GamepadSession(client);
  const devices = client instanceof DeviceController ? client : undefined;
  return render(<App gamepad={gamepad} devices={devices} pad={new PadController()} capture={new CaptureController()} />);
};
async function show(route: string, client?: ControllerClient) {
  location.hash = `#/${route}`;
  start(client);
  // 等启动时的内容恢复完成。
  await waitFor(() => {
    const buttons = screen.queryAllByRole<HTMLButtonElement>("button", { name: /^(打开(?!虚拟手柄)|换一份)/ });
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
  shipped.load = async () => null;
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

  it("首页的功能一览标明虚拟手柄可用，自动建造开发中", () => {
    location.hash = href("home");
    start();
    const status = (name: string) => {
      const row = screen.getByRole("rowheader", { name }).closest("tr")!;
      return within(row).getAllByRole("cell").at(-1)!.textContent;
    };
    expect(status("虚拟手柄")).toBe("可用");
    expect(status("自动建造")).toBe("开发中");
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

it("按名称或编号查找素材", async () => {
  desktop(FURNITURE);
  await show("materials");
  const total = furniture.catalog.entries.length;
  expect(screen.getByText(`${total} 个结果`)).toBeTruthy();
  await userEvent.type(screen.getByRole("searchbox"), "FURN_bench");
  expect(screen.getByText("1 个结果")).toBeTruthy();
  await userEvent.type(screen.getByRole("searchbox"), "不存在");
  expect(screen.getByText(/没有符合条件/)).toBeTruthy();
});

it("按分类筛选素材", async () => {
  desktop(FURNITURE);
  await show("materials");
  const { entries } = furniture.catalog;
  const wanted = entries.filter((e) => e.category === entries[0]!.category);
  expect(wanted.length).toBeLessThan(entries.length);
  await userEvent.selectOptions(screen.getByRole("combobox", { name: "分类" }), entries[0]!.category);
  expect(screen.getByText(`${wanted.length} 个结果`)).toBeTruthy();
});

describe("素材包图标", () => {
  const manifest = {
    schema_version: "resourcepack/0.1",
    name: "测试图标",
    asset_key_pattern: "test:item/{id}",
    icon_path_template: "icons/{id:04d}.png",
  };
  /** 只有文件头的 PNG：jsdom 不解码图片。 */
  const png = Uint8Array.of(137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 8, 0, 0, 0, 8);
  const total = 3000;
  const many = snapshot(
    {
      catalog: {
        ...furniture.catalog,
        entries: Array.from({ length: total }, (_, i) => ({
          ...furniture.catalog.entries[0]!,
          id: String(i + 1),
          assetKey: `test:item/${i + 1}`,
          name: `奖杯`,
        })),
      },
      blueprint: null,
    },
    null,
  );
  const read = ({ path }: Record<string, unknown>) => {
    if (path === "pack.json") return new TextEncoder().encode(JSON.stringify(manifest)).buffer;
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
  const images = () => [...document.querySelectorAll<HTMLImageElement>(".pl-app-entries img")];
  const region = () => screen.getByRole("region", { name: "素材条目" });

  it("恢复上次的素材包，只读取看得见的图标，停用后全部释放", async () => {
    const { calls, names } = desktop(many, {
      restore_recent: () => ({ pack: 3, problems: [] }),
      read_asset_pack_file: read,
      close_asset_pack: () => undefined,
    });
    await show("materials");
    await waitFor(() => expect(images().length).toBeGreaterThan(5));
    expect(screen.getByText("测试图标")).toBeTruthy();
    const reads = () => calls.filter(([name]) => name === "read_asset_pack_file");
    expect(reads().every(([, args]) => args.pack === 3)).toBe(true);
    expect(reads().length).toBeLessThan(30);
    expect(screen.getAllByRole("row").length).toBeLessThan(40);

    region().scrollTop = 53 * 2000;
    fireEvent.scroll(region());
    expect(screen.getByText("2001")).toBeTruthy();
    await waitFor(() => expect(reads().some(([, args]) => args.path === "icons/2001.png")).toBe(true));
    expect(reads().length).toBeLessThan(60);

    await userEvent.click(screen.getByRole("button", { name: "停用素材包" }));
    await waitFor(() => expect(images()).toHaveLength(0));
    expect(live.size).toBe(0);
    expect(names()).toContain("close_asset_pack");
  });

  it("在素材页与沙盘之间切换时，慢盘在途图标读取不会叠加超过 6 个，并传入 2 MiB 上限", async () => {
    let inflight = 0;
    let peak = 0;
    const iconLimits: unknown[] = [];
    const pending: (() => void)[] = [];
    const slowRead = ({ path, maxBytes }: Record<string, unknown>) => {
      if (path === "pack.json") return new TextEncoder().encode(JSON.stringify(manifest)).buffer;
      iconLimits.push(maxBytes);
      inflight++;
      peak = Math.max(peak, inflight);
      return new Promise<ArrayBuffer>((done) =>
        pending.push(() => {
          inflight--;
          done(png.buffer);
        }),
      );
    };
    const manyWithEditor: Snapshot = {
      ...many,
      editor: {
        ...many.editor,
        catalog: {
          ...catalogFile,
          placeables: catalogFile.placeables.map((p, i) => ({ ...p, asset_key: `test:item/${i + 1}` })),
        } as Snapshot["editor"]["catalog"],
      },
    };
    desktop(manyWithEditor, {
      restore_recent: () => ({ pack: 3, problems: [] }),
      read_asset_pack_file: slowRead,
    });
    try {
      await show("materials");
      await waitFor(() => expect(inflight).toBe(6));
      // 6 个慢读仍在途时切到首页再切回素材页，以及切到沙盘，全局在途总数始终不超过 6。
      await goto("home", "首页");
      await goto("materials", "素材与背包");
      await goto("island", "岛屿沙盘");
      await waitFor(() => expect(document.querySelector(".pl-island")).toBeTruthy());
      await new Promise((done) => setTimeout(done, 50));
      expect(peak).toBeLessThanOrEqual(6);
      expect(iconLimits.length).toBeGreaterThan(0);
      expect(iconLimits.every((limit) => limit === 2 * 1024 * 1024)).toBe(true);
    } finally {
      while (pending.length > 0) {
        pending.shift()!();
        await new Promise((done) => setTimeout(done, 0));
      }
    }
  });

  it("后端返回 file_too_large 时视为永久不可用，反复滚回不再重复读取", async () => {
    let hugeReads = 0;
    desktop(many, {
      restore_recent: () => ({ pack: 3, problems: [] }),
      read_asset_pack_file: ({ path }) => {
        if (path === "pack.json") return new TextEncoder().encode(JSON.stringify(manifest)).buffer;
        if (path === "icons/0001.png") {
          hugeReads++;
          throw "file_too_large";
        }
        return png.buffer;
      },
    });
    await show("materials");
    await waitFor(() => expect(hugeReads).toBe(1));
    // 滚远再滚回：若是临时错误会最多重试 3 次；永久超限只读 1 次。
    region().scrollTop = 53 * 2000;
    fireEvent.scroll(region());
    await waitFor(() => expect(screen.getByText("2001")).toBeTruthy());
    region().scrollTop = 0;
    fireEvent.scroll(region());
    await waitFor(() => expect(screen.getByText("1")).toBeTruthy());
    await new Promise((done) => setTimeout(done, 50));
    expect(hugeReads).toBe(1);
  });

  const lost = { kind: "pack", failure: { fileName: "我的图标", code: "pack_not_readable", detail: "" } };
  const chooser = () => screen.getByRole<HTMLButtonElement>("button", { name: "选择素材包文件夹" });
  const bad = (text: string) => () => new TextEncoder().encode(text).buffer;

  it("上次的素材包不在时，首页说明原因；取消选择后提示和入口还在；可以不再使用", async () => {
    const { names } = desktop(FURNITURE, {
      restore_recent: () => ({ pack: null, problems: [lost] }),
      open_asset_pack: () => null,
      close_asset_pack: () => undefined,
    });
    await show("home");
    expect(await screen.findByText("素材包文件夹打不开")).toBeTruthy();
    expect(screen.getByText("我的图标")).toBeTruthy();
    await userEvent.click(chooser());
    await waitFor(() => expect(names()).toContain("open_asset_pack"));
    await waitFor(() => expect(chooser().disabled).toBe(false));
    expect(screen.getByText("素材包文件夹打不开")).toBeTruthy();

    await userEvent.click(screen.getByRole("button", { name: "不再使用上次的素材包" }));
    await waitFor(() => expect(screen.queryByText("素材包文件夹打不开")).toBeNull());
    expect(names()).toContain("close_asset_pack");
    await goto("materials", "素材与背包");
    expect(screen.queryByRole("button", { name: /不再使用|停用/ })).toBeNull();
  });

  it("首页上的操作命令本身失败时也有提示，入口还在", async () => {
    const broken = () => {
      throw new Error("内部错误");
    };
    desktop(FURNITURE, {
      restore_recent: () => ({ pack: null, problems: [lost] }),
      open_asset_pack: broken,
      close_asset_pack: broken,
    });
    await show("home");
    await userEvent.click(await screen.findByRole("button", { name: "选择素材包文件夹" }));
    expect(await screen.findByText("桌面后端没有响应")).toBeTruthy();
    await userEvent.click(screen.getByRole("button", { name: "不再使用上次的素材包" }));
    await waitFor(() => expect(chooser().disabled).toBe(false));
    expect(screen.getByText("桌面后端没有响应")).toBeTruthy();
    expect(screen.getByRole("button", { name: "不再使用上次的素材包" })).toBeTruthy();
  });

  it("恢复命令本身失败时照常启动，并在首页提示", async () => {
    const { names } = desktop(FURNITURE, {
      restore_recent: () => {
        throw new Error("内部错误");
      },
      close_asset_pack: () => undefined,
    });
    await show("home");
    expect(await screen.findByText(/没有恢复上次打开的内容/)).toBeTruthy();
    expect(screen.getAllByText(furniture.catalog.fileName).length).toBeGreaterThan(0);
    await userEvent.click(screen.getByRole("button", { name: "不再使用上次的素材包" }));
    await waitFor(() => expect(screen.queryByText(/没有恢复上次打开的内容/)).toBeNull());
    expect(names()).toContain("close_asset_pack");
  });

  it("上次的位置迟迟没有响应时，界面照常可用；手动选的不会被晚到的结果盖住", async () => {
    let finish = (_: unknown) => {};
    const { calls } = desktop(EMPTY, {
      restore_recent: () => new Promise((done) => (finish = done)),
      open_asset_pack: () => 9,
      keep_asset_pack: () => undefined,
      read_asset_pack_file: read,
      open_catalog: () => ({ status: "opened", snapshot: many }),
    });
    await show("materials");
    expect(screen.getByText(/正在打开上次的素材目录/)).toBeTruthy();
    await userEvent.click(screen.getByRole("button", { name: "打开素材目录" }));
    await userEvent.click(chooser());
    await waitFor(() => expect(images().length).toBeGreaterThan(5));
    finish({ pack: 3, problems: [{ ...lost, kind: "catalog" }, lost] });
    await waitFor(() => expect(screen.queryByText(/正在打开上次/)).toBeNull());
    expect(screen.queryByText("素材包文件夹打不开")).toBeNull();
    expect(images().length).toBeGreaterThan(5);
    const reads = calls.filter(([name]) => name === "read_asset_pack_file");
    expect(reads.every(([, args]) => args.pack === 9)).toBe(true);
  });

  it("晚到的素材目录会显示出来", async () => {
    let finish = (_: unknown) => {};
    let now = EMPTY;
    desktop(EMPTY, {
      restore_recent: () => new Promise((done) => (finish = done)),
      get_snapshot: () => now,
    });
    await show("materials");
    now = FURNITURE;
    finish({ catalog: true, pack: null, problems: [] });
    expect(await screen.findByText(`${furniture.catalog.entries.length} 个结果`)).toBeTruthy();
  });

  it("慢盘启动时用户已手动打开目录并修改规划，晚到的恢复不得重新取快照或重置编辑器", async () => {
    let finish = (_: unknown) => {};
    let now = EMPTY;
    const { calls } = desktop(EMPTY, {
      restore_recent: () => new Promise((done) => (finish = done)),
      get_snapshot: () => now,
      open_catalog: () => {
        now = FURNITURE;
        return { status: "opened", snapshot: FURNITURE };
      },
    });
    await show("materials");
    await userEvent.click(screen.getByRole("button", { name: "打开素材目录" }));
    await goto("island", "岛屿沙盘");
    await waitFor(() => expect(document.querySelector(".pl-island")).toBeTruthy());
    const island = document.querySelector(".pl-island")!;
    fireEvent.keyDown(island, { key: "a", ctrlKey: true });
    fireEvent.keyDown(island, { key: "Delete" });
    expect(island.querySelector(".pl-status")!.textContent).toContain("0 个物件");
    expect(screen.getByText("有未保存的改动")).toBeTruthy();

    const snapshotCallsBefore = calls.filter(([name]) => name === "get_snapshot").length;
    finish({ catalog: true, pack: null, problems: [] });
    await new Promise((done) => setTimeout(done, 50));

    expect(calls.filter(([name]) => name === "get_snapshot")).toHaveLength(snapshotCallsBefore);
    expect(document.querySelector(".pl-island .pl-status")!.textContent).toContain("0 个物件");
    expect(screen.getByText("有未保存的改动")).toBeTruthy();
  });

  it("旧素材包清单还在读取时用户换了包，晚到的旧包不得盖住新选的", async () => {
    let finishOldManifest: ((buf: ArrayBuffer) => void) | null = null;
    const oldManifest = { ...manifest, name: "旧素材包" };
    const newManifest = { ...manifest, name: "新素材包" };
    const { calls } = desktop(many, {
      restore_recent: () => ({ catalog: false, pack: 3, problems: [] }),
      open_asset_pack: () => 4,
      keep_asset_pack: () => undefined,
      read_asset_pack_file: (args) => {
        if (args.pack === 3 && args.path === "pack.json") {
          return new Promise<ArrayBuffer>((done) => {
            finishOldManifest = done;
          });
        }
        if (args.pack === 4 && args.path === "pack.json") {
          return new TextEncoder().encode(JSON.stringify(newManifest)).buffer;
        }
        return png.buffer;
      },
    });
    await show("materials");
    await waitFor(() => expect(finishOldManifest).not.toBeNull());

    await userEvent.click(chooser());
    expect(await screen.findByText("新素材包")).toBeTruthy();
    await waitFor(() => expect(images().length).toBeGreaterThan(5));

    finishOldManifest!(new TextEncoder().encode(JSON.stringify(oldManifest)).buffer);
    await new Promise((done) => setTimeout(done, 50));

    expect(screen.getByText("新素材包")).toBeTruthy();
    expect(screen.queryByText("旧素材包")).toBeNull();
    const oldIconReads = calls.filter(
      ([name, args]) => name === "read_asset_pack_file" && args.pack === 3 && args.path !== "pack.json",
    );
    expect(oldIconReads).toHaveLength(0);
  });

  it.each([
    ["不是 JSON", "{", /不是有效的 JSON/],
    ["版本不支持", JSON.stringify({ ...manifest, schema_version: "resourcepack/9" }), /版本不受支持/],
    ["模板不合法", JSON.stringify({ ...manifest, icon_path_template: "../{id}.png" }), /或 \.\. 目录/],
    ["没有清单", null, /文件夹里没有 pack\.json/],
  ])("选中的文件夹%s时说明原因，保留并继续使用原来的素材包，不记住新的", async (_, text, reason) => {
    const { calls, names } = desktop(many, {
      restore_recent: () => ({ pack: 3, problems: [] }),
      open_asset_pack: () => 4,
      read_asset_pack_file: (args) => {
        if (args.pack !== 4) return read(args);
        if (text === null) throw "file_not_found";
        return bad(text)();
      },
    });
    await show("materials");
    await waitFor(() => expect(images().length).toBeGreaterThan(5));
    await userEvent.click(screen.getByRole("button", { name: "换一个素材包" }));
    expect(await screen.findByText(reason)).toBeTruthy();
    expect(screen.getByText(/仍使用原来的素材包/)).toBeTruthy();
    expect(screen.getByText("测试图标")).toBeTruthy();
    expect(images().length).toBeGreaterThan(5);
    expect(names()).not.toContain("keep_asset_pack");
    const used = calls.filter(([name, args]) => name === "read_asset_pack_file" && args.pack === 4);
    expect(used.map(([, args]) => args.path)).toEqual(["pack.json"]);
  });

  it("选对之后才记住新的素材包", async () => {
    const { calls } = desktop(many, {
      open_asset_pack: () => 4,
      keep_asset_pack: () => undefined,
      read_asset_pack_file: read,
    });
    await show("materials");
    await userEvent.click(chooser());
    await waitFor(() => expect(images().length).toBeGreaterThan(5));
    expect(calls).toContainEqual(["keep_asset_pack", { pack: 4 }]);
  });

  it("记住的素材包后来变坏时，启动后在首页说明，可以不再使用", async () => {
    const { names } = desktop(FURNITURE, {
      restore_recent: () => ({ pack: 3, problems: [] }),
      read_asset_pack_file: bad("[]"),
      close_asset_pack: () => undefined,
    });
    await show("home");
    expect(await screen.findByText(/版本不受支持/)).toBeTruthy();
    await userEvent.click(screen.getByRole("button", { name: "不再使用上次的素材包" }));
    await waitFor(() => expect(screen.queryByText(/版本不受支持/)).toBeNull());
    expect(names()).toContain("close_asset_pack");
  });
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
    expect(pieces()).toContain("0 个物件，范围 160×64×160");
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
    await click("新建规划");
    await waitFor(() => expect(pieces()).toContain("0 个物件，范围 160×64×160"));
    expect(names().at(-1)).toBe("close_blueprint");
  });

  describe("默认岛与自己的扫描数据", () => {
    const loaded = (island: string | null, added: unknown = null) => ({ status: "loaded", island, added });
    const start = blank();
    const terrain = () => screen.getByText(/^沙盘地形：/).textContent;
    const empty = JSON.stringify({ ...JSON.parse(presetFile), layers: [{ id: "open-air", chunks: [] }] });
    // 样本岛占一格宽两个块，见 crates/island_map/tests/data。
    const SAMPLE = /0 个物件，范围 \d+×\d+×\d+/;
    const DEMO = "0 个物件，范围 160×64×160";

    it("没有用户数据时打开默认岛，不再是示意小岛", async () => {
      shipped.load = async () => presetFile;
      desktop(start);
      await show("island");
      await waitFor(() => expect(pieces()).toMatch(SAMPLE));
      expect(pieces()).not.toContain(DEMO);
      expect(terrain()).toBe("沙盘地形：默认岛");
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
      desktop(start);
      await show("island");
      await waitFor(() => expect(pieces()).toContain(DEMO));
      expect(screen.getByText(text)).toBeTruthy();
      expect(document.body.textContent).toContain("示意小岛，不是真实地形");
    });

    it("默认岛坏了也不影响用户自己的数据", async () => {
      shipped.load = async () => "{坏";
      desktop(start, { read_my_island: () => loaded(mineFile) });
      await show("island");
      await waitFor(() => expect(pieces()).toMatch(SAMPLE));
      expect(pieces()).not.toContain(DEMO);
      expect(terrain()).toBe("沙盘地形：你的扫描数据");
      expect(document.body.textContent).toContain("现在只显示你自己的扫描数据");
    });

    it.each([
      ["后端读不出", () => ({ status: "failed", failure: { fileName: "my-island.json", code: "my_island_invalid", detail: "x" } })],
      ["内容不对", () => loaded("{}")],
    ])("用户数据%s时说明原因，仍显示默认岛，并可以清空", async (_, reply) => {
      shipped.load = async () => presetFile;
      desktop(start, { read_my_island: reply });
      await show("island");
      await waitFor(() => expect(pieces()).toMatch(SAMPLE));
      expect(screen.getByText("本机保存的扫描数据读不出来")).toBeTruthy();
      expect(terrain()).toBe("沙盘地形：默认岛");
      expect(screen.getByRole("button", { name: "清空扫描数据" })).toBeTruthy();
    });

    it("读取命令没有执行成功时照常打开", async () => {
      desktop(start, {
        read_my_island: () => {
          throw new Error("boom");
        },
      });
      await show("island");
      await waitFor(() => expect(pieces()).toContain(DEMO));
      expect(screen.getByText("桌面后端没有响应")).toBeTruthy();
    });

    it("导入后盖在默认岛上，清空要再确认一次，之后回到默认岛", async () => {
      shipped.load = async () => presetFile;
      const added = { filled: 9, confirmed: 0, conflicts: 1, keptCorrections: 2 };
      const { names } = desktop(start, {
        add_island_scan: () => loaded(mineFile, added),
        clear_my_island: () => loaded(null),
      });
      await show("island");
      await waitFor(() => expect(pieces()).toMatch(SAMPLE));
      await click("导入扫描结果");
      expect(await screen.findByText(/新看清 9 格.*前后矛盾 1 格；2 格与你改正过的不符/)).toBeTruthy();
      expect(terrain()).toBe("沙盘地形：默认岛，加上你的扫描数据");
      await click("清空扫描数据");
      expect(names()).not.toContain("clear_my_island");
      await click("返回");
      await click("清空扫描数据");
      await click("确定清空");
      await waitFor(() => expect(terrain()).toBe("沙盘地形：默认岛"));
      expect(names().filter((n) => n.endsWith("_my_island"))).toEqual(["clear_my_island"]);
    });

    it("导入不成时原来的都不变", async () => {
      shipped.load = async () => presetFile;
      const failure = { fileName: "总图.csv", code: "island_invalid", detail: "x" };
      const { names } = desktop(start, { add_island_scan: () => ({ status: "failed", failure }) });
      await show("island");
      await click("导入扫描结果");
      expect(await screen.findByText("这不是能用的扫描结果")).toBeTruthy();
      expect(document.body.textContent).toContain("你的扫描数据没有改动");
      expect(terrain()).toBe("沙盘地形：默认岛");
      expect(names()).toEqual(["get_snapshot", "add_island_scan"]);
    });

    it("换地形前先问未保存的改动", async () => {
      const { names } = desktop(FURNITURE, { add_island_scan: () => loaded(mineFile) });
      await show("island");
      await edit();
      await click("导入扫描结果");
      expect(dialog()).toBeTruthy();
      await click("返回");
      expect(names()).not.toContain("add_island_scan");
      expect(screen.getByText("有未保存的改动")).toBeTruthy();
    });

    it("新建规划用的是现在的岛", async () => {
      shipped.load = async () => presetFile;
      desktop(FURNITURE, { close_blueprint: () => start });
      await show("island");
      await waitFor(() => expect(editor()).toBeTruthy());
      fireEvent.submit(document.querySelector(".pl-dialog form")!);
      await screen.findByText("新规划");
      expect(pieces()).toMatch(SAMPLE);
      expect(pieces()).not.toContain(DEMO);
    });
  });

  it("没有素材目录时引导先打开", async () => {
    desktop(EMPTY);
    await show("island");
    expect(screen.getByText(/先打开素材目录/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "打开素材目录" })).toBeTruthy();
  });

  it("素材包切页后仍在，读取时带上编号", async () => {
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
    });
    await show("island");
    await waitFor(() => expect(editor()).toBeTruthy());
    await click("素材包");
    expect(await screen.findByText(/「贴图」有 1 项不可用/)).toBeTruthy();
    const reads = () => calls.filter(([name]) => name === "read_asset_pack_file");
    const before = reads().length;
    expect(reads().every(([, args]) => args.pack === 7)).toBe(true);
    await goto("home", "首页");
    await goto("island", "岛屿沙盘");
    expect(await screen.findByText(/「贴图」有 1 项不可用/)).toBeTruthy();
    expect(reads().length).toBeGreaterThan(before);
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
