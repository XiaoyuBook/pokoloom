import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "./App";
import type { BlueprintView, OpenOutcome, Workspace } from "./api";
// 由 Rust 测试生成，见 src-tauri/tests/workspace.rs。
import broken from "./api/fixtures/broken-blueprint.json";
import furniture from "./api/fixtures/furniture.json";
import ground from "./api/fixtures/ground.json";
import mismatched from "./api/fixtures/mismatched-blueprint.json";
import unchecked from "./api/fixtures/unchecked.json";
import openOutcomes from "./api/fixtures/open-outcomes.json";
import { ROUTES, href } from "./routes";

const EMPTY: Workspace = { catalog: null, blueprint: null };
const loaded = furniture as unknown as Workspace;
const withPlan = (plan: unknown): Workspace => ({ ...loaded, blueprint: plan as BlueprintView });

/** 假装运行在桌面软件里：只替换进程间通信，其余都是真实代码。 */
function desktop(workspace: Workspace, open: () => OpenOutcome | Promise<OpenOutcome> = () => ({ status: "cancelled" })) {
  vi.stubGlobal("isTauri", true);
  const calls: string[] = [];
  mockIPC((command) => {
    calls.push(command);
    return command === "get_workspace" ? workspace : open();
  });
  return calls;
}

async function show(route: string) {
  location.hash = `#/${route}`;
  render(<App />);
  // 等启动时的内容恢复完成。
  await waitFor(() => expect(screen.queryAllByRole("button", { name: /打开|换一份/ }).every((b) => !(b as HTMLButtonElement).disabled)).toBe(true));
}

beforeEach(() => {
  vi.stubGlobal("scrollTo", () => {});
  vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
  localStorage.clear();
});
afterEach(() => {
  cleanup();
  clearMocks();
  vi.unstubAllGlobals();
});

describe("外壳", () => {
  it.each(ROUTES.map((r) => [r.title, r.id] as const))("%s：设备未连接，急停不可用", async (title, id) => {
    location.hash = href(id);
    render(<App />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe(title);
    expect(screen.getByRole("link", { current: "page" }).textContent).toBe(title);
    const stop = screen.getByRole<HTMLButtonElement>("button", { name: /急停/ });
    expect(stop.disabled).toBe(true);
    expect(stop.textContent).toContain("未连接");
    expect(within(screen.getByLabelText("设备状态")).getAllByText("未连接")).toHaveLength(2);
  });

  it("未知地址回到首页，换页后焦点落在标题", async () => {
    location.hash = "#/nowhere";
    render(<App />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("首页");
    location.hash = "#/build";
    const heading = await screen.findByRole("heading", { level: 1, name: "自动建造" });
    await waitFor(() => expect(document.activeElement).toBe(heading));
  });

  it("主题写到根节点并记住选择", async () => {
    location.hash = "#/settings";
    render(<App />);
    expect(document.documentElement.dataset.theme).toBe("dark");
    await userEvent.click(screen.getByRole("radio", { name: "浅色" }));
    expect(document.documentElement.dataset.theme).toBe("light");
    cleanup();
    render(<App />);
    expect(screen.getByRole<HTMLInputElement>("radio", { name: "浅色" }).checked).toBe(true);
  });
});

describe("打开文件", () => {
  it("浏览器中禁用并说明原因", () => {
    location.hash = "#/blueprints";
    render(<App />);
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "打开蓝图" }).disabled).toBe(true);
    expect(screen.getByText(/需要桌面软件/)).toBeTruthy();
  });

  it("成功后显示材料数量和校验结论", async () => {
    const opened = openOutcomes.find((outcome) => outcome.status === "opened")!;
    const calls = desktop(EMPTY, () => opened as OpenOutcome);
    await show("blueprints");
    await userEvent.click(screen.getByRole("button", { name: "打开蓝图" }));
    expect(await screen.findByText("没有发现错误")).toBeTruthy();
    expect(screen.getByText(/不能用于实机施工/)).toBeTruthy();
    expect(screen.getByRole("row", { name: /blk_brick 100$/ })).toBeTruthy();
    expect(calls.at(-1)).toBe("open_blueprint");
  });

  it("失败时说明原因，并保留原来的内容", async () => {
    desktop(loaded, () => ({
      status: "failed",
      failure: { fileName: "坏文件.json", code: "invalid_json", detail: "$" },
    }));
    await show("blueprints");
    await userEvent.click(screen.getByRole("button", { name: "换一份蓝图" }));
    expect(await screen.findByText("不是有效的 JSON 文件")).toBeTruthy();
    expect(screen.getByText("坏文件.json")).toBeTruthy();
    expect(screen.getByText("材料数量")).toBeTruthy();
    expect(screen.getAllByText(loaded.blueprint!.fileName).length).toBeGreaterThan(1);
  });

  it("取消时保留内容，后端出错后可以重试", async () => {
    let crash = false;
    desktop(loaded, () => {
      if (crash) throw new Error("boom");
      return { status: "cancelled" };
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
    let finish!: (outcome: OpenOutcome) => void;
    const calls = desktop(EMPTY, () => new Promise((resolve) => (finish = resolve)));
    await show("home");
    await userEvent.click(screen.getByRole("button", { name: "打开蓝图" }));
    const other = screen.getByRole<HTMLButtonElement>("button", { name: "打开素材目录" });
    expect(other.disabled).toBe(true);
    await userEvent.click(other);
    expect(calls.filter((c) => c.startsWith("open_"))).toEqual(["open_blueprint"]);
    finish({ status: "cancelled" });
    await waitFor(() => expect(other.disabled).toBe(false));
  });
});

describe("校验结果", () => {
  it("显示 1,001 条错误的截断总数并保持安全整数格式", async () => {
    const plan = structuredClone(ground.blueprint) as unknown as BlueprintView;
    plan.check = {
      state: "checked",
      catalogMatches: true,
      level: "view_only",
      reasons: ["invalid_blueprint"],
      errorCount: 1_001,
      errors: Array.from({ length: 500 }, (_, i) => ({ code: "invalid_json", path: "fills[" + i + "]", detail: "bad" })),
    };
    desktop(withPlan(plan));
    await show("blueprints");
    expect(screen.getByText("只列出前 500 处，共 1,001 处。")).toBeTruthy();
    expect(screen.queryByText(/480/)).toBeNull();

    plan.check.errorCount = 5_000_000_000;
    desktop(withPlan(plan));
    cleanup();
    await show("blueprints");
    expect(screen.getAllByText(/5,000,000,000/).length).toBeGreaterThanOrEqual(2);
  });

  it("混合错误码时保留单条错误并只给超限组通用提示", async () => {
    const plan = structuredClone(ground.blueprint) as unknown as BlueprintView;
    plan.check = {
      state: "checked",
      catalogMatches: true,
      level: "view_only",
      reasons: ["invalid_blueprint"],
      errorCount: 22,
      errors: [
        ...Array.from({ length: 21 }, (_, i) => ({ code: "geometry_conflict", path: "fills[" + i + "]", detail: "bad" })),
        { code: "keep_overlap", path: "zones[0]", detail: "bad" },
      ],
    };
    desktop(withPlan(plan));
    await show("blueprints");
    expect(screen.getByText("两处占用同一格")).toBeTruthy();
    expect(screen.getByText("计划占用了保留区")).toBeTruthy();
    expect(screen.getByText("另有 1 处同类错误。")).toBeTruthy();
    expect(screen.queryByText("另有更多同类错误。")).toBeNull();
  });

  it("列出全部错误的中文说明和位置", async () => {
    desktop(withPlan(broken));
    await show("blueprints");
    const { check } = broken as unknown as BlueprintView;
    if (check.state !== "checked") throw new Error("样例应已校验");
    expect(check.errorCount).toBeGreaterThan(2);
    expect(screen.getByText(`发现 ${check.errorCount} 处错误`)).toBeTruthy();
    expect(screen.getByText("两处占用同一格")).toBeTruthy();
    expect(screen.getByText("素材目录里没有这个物件")).toBeTruthy();
    expect(screen.getByText("物件 bench-0，涂装 1")).toBeTruthy();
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

    desktop(unchecked as unknown as Workspace);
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
  desktop(loaded);
  await show("materials");
  const total = loaded.catalog!.entries.length;
  expect(screen.getByText(`${total} 个结果`)).toBeTruthy();
  await userEvent.type(screen.getByRole("searchbox"), "FURN_bench");
  expect(screen.getByText("1 个结果")).toBeTruthy();
  await userEvent.type(screen.getByRole("searchbox"), "不存在");
  expect(screen.getByText(/没有符合条件/)).toBeTruthy();
});
