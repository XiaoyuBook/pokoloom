import { GamepadSession } from "@pokoloom/virtual-gamepad";
import type { ControllerClient } from "@pokoloom/virtual-gamepad";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import type { RenderResult } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, vi } from "vitest";
import catalogFile from "../../../../tools/catalog/samples/catalog.sample.json";
import furnitureFile from "../../../../examples/blueprint_rotating_furniture.json";
import groundFile from "../../../../examples/blueprint_m1_ground_10x10.json";
import { App } from "../App";
import { CaptureController, DeviceController, PadController } from "../api";
import type { Snapshot, Workspace } from "../api";
// 由 Rust 测试生成，见 src-tauri/tests/workspace.rs 与 src-tauri/tests/gamepad.rs。
import furniture from "../api/fixtures/furniture.json";
import gamepadViews from "../api/fixtures/gamepad.json";
import ground from "../api/fixtures/ground.json";
import padViews from "../api/fixtures/pad.json";
import type { PaperId, TicketId } from "../desk/papers";

const preset = vi.hoisted(() => ({ load: async (): Promise<string | null> => null }));
vi.mock("../preset", () => ({ loadPreset: () => preset.load() }));
/** 随软件发布的默认岛会随扫描进度更换，测试里另给一份，不受它影响。 */
export const shipped = preset;

// jsdom 不排版，说不出哪个位置上是谁。
document.elementFromPoint = () => null;

/** Rust 端返回的内容：界面数据来自生成的样例，编辑器数据取自仓库里的同一份文件。 */
export function snapshot(workspace: unknown, blueprint: unknown): Snapshot {
  return { workspace: workspace as Workspace, editor: { catalog: catalogFile, blueprint } } as Snapshot;
}
export const GROUND = snapshot(ground, groundFile);
/** 四张长椅，在岛上能编辑。 */
export const FURNITURE = snapshot(furniture, furnitureFile);
/** 第一次启动：没有素材目录，也没有蓝图。 */
export const EMPTY = snapshot({ catalog: null, blueprint: null }, null);
EMPTY.editor.catalog = null;
export const withPlan = (plan: unknown): Snapshot => snapshot({ ...furniture, blueprint: plan }, furnitureFile);

export type Reply = (args: Record<string, unknown>) => unknown;
/** 假装运行在桌面软件里：只替换进程间通信，其余都是真实代码。没有预期的命令会报错。 */
export function desktop(start: Snapshot, replies: Record<string, Reply> = {}) {
  vi.stubGlobal("isTauri", true);
  const calls: [string, Record<string, unknown>][] = [];
  let epoch = 0;
  const usual: Record<string, Reply> = {
    get_snapshot: () => start,
    restore_recent: () => ({ catalog: false, blueprint: false, pack: null, problems: [] }),
    read_my_island: () => ({ status: "loaded", island: null, added: null }),
    begin_close_session: () => ++epoch,
    set_unsaved: () => undefined,
    gamepad_state: () => gamepadViews.idle,
    pad_state: () => padViews.closed,
    capture_state: () => ({ version: 0, generation: 0, phase: "idle", source: null, error: null, unreleased: false }),
    capture_sources: () => [],
    "plugin:event|listen": () => 1,
    "plugin:event|unlisten": () => undefined,
  };
  mockIPC((command, args) => {
    const known = args as Record<string, unknown>;
    calls.push([command, known]);
    const reply = replies[command] ?? usual[command];
    if (!reply) throw new Error(`没有预期的命令 ${command}`);
    return reply(known);
  }, { shouldMockEvents: true });
  const quiet = ["read_my_island", "set_unsaved", "begin_close_session", "restore_recent"];
  const files = (name: string) =>
    !quiet.includes(name) && !/^(gamepad|pad|capture)_/.test(name) && !name.startsWith("plugin:event");
  return {
    calls,
    /** 按先后列出读写文件的命令。 */
    names: () => calls.map(([name]) => name).filter(files),
  };
}

let gamepad: GamepadSession | undefined;
/** 打开软件。给出 `client` 时用它代替真实设备，这时不能选择设备。 */
export function launch(client: ControllerClient = new DeviceController(), capture = new CaptureController()): RenderResult {
  gamepad = new GamepadSession(client);
  const devices = client instanceof DeviceController ? client : undefined;
  return render(<App gamepad={gamepad} devices={devices} pad={new PadController()} capture={capture} />);
}
/** 打开软件，等启动时的内容恢复完成，能打开文件了。 */
export async function start(client?: ControllerClient): Promise<void> {
  launch(client);
  await waitFor(() => {
    const button = ticket("plan").parentElement!.querySelector<HTMLButtonElement>(".pl-app-ticket-mark button");
    expect(button?.disabled ?? false).toBe(false);
    expect(document.querySelector(".pl-app-opening")).toBeNull();
  });
  // 画面刚换好时，自己要翻出来的信纸可能还差一步。这时点票签，会把它又收回去。
  await act(async () => {});
}

/** 让主机画面真的画得出来：每隔一小会儿来一帧。返回值用来答复 `capture_frame`。 */
export function film(): () => Promise<ArrayBuffer> {
  vi.stubGlobal("createImageBitmap", async () => ({ close() {} }));
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(function (this: HTMLCanvasElement) {
    return (this.ariaLabel === "主机画面" ? { clearRect() {}, drawImage() {} } : null) as never;
  });
  let seq = 0;
  return async () => {
    await new Promise((resolve) => setTimeout(resolve, 20));
    const data = new Uint8Array(20);
    new Uint32Array(data.buffer, 0, 4).set([++seq, 5, 1280, 720]);
    return data.buffer;
  };
}

/** 在测试文件开头调用一次：每个测试都从干净的窗口开始。 */
export function isolate(): void {
  beforeEach(() => {
    vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
    localStorage.clear();
    shipped.load = async () => null;
    // jsdom 没有 WebGL。
    vi.spyOn(console, "error").mockImplementation(() => {});
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  });
  afterEach(() => {
    cleanup();
    gamepad?.dispose();
    clearMocks();
    vi.unstubAllGlobals();
  });
}

/** 左下角的票签。大小两种写法不同，所以按编号找。 */
export const ticket = (id: TicketId): HTMLButtonElement => document.querySelector(`[data-ticket="${id}"]`)!;
/** 开着的那张信纸。 */
export const letter = (): HTMLElement | null => document.querySelector(".pl-app-letter");
/** 从票签后面抽出信纸。已经开着就不动。 */
export async function openLetter(id: TicketId): Promise<HTMLElement> {
  if (ticket(id).getAttribute("aria-expanded") !== "true") await userEvent.click(ticket(id));
  return letter()!;
}
const SHEETS = {
  drawing: ["plan", "平面图、材料和明细"],
  catalog: ["plan", "查找条目"],
  keys: ["device", "查看和修改"],
} as const satisfies Partial<Record<PaperId, readonly [TicketId, string]>>;
/** 铺开大信纸：蓝图内容、素材目录、键位。 */
export async function openSheet(id: keyof typeof SHEETS): Promise<HTMLElement> {
  const [from, link] = SHEETS[id];
  await openLetter(from);
  await userEvent.click(screen.getByRole("button", { name: link }));
  return letter()!;
}
export const closeLetter = () => userEvent.click(screen.getByRole("button", { name: "收起" }));
/** 按 F 互换。焦点要不在输入框里。 */
export const swap = () => userEvent.keyboard("f");
/** 此刻谁做主角。 */
export const lead = () => document.querySelector<HTMLElement>(".pl-app")!.dataset.lead;
export const stopButton = () => screen.getByRole<HTMLButtonElement>("button", { name: /急停/ });
