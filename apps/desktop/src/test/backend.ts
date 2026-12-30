import { emit } from "@tauri-apps/api/event";
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { act } from "@testing-library/react";
import { vi } from "vitest";
import type { GamepadView, PadView } from "../api";
// 由 Rust 测试生成，见 src-tauri/tests 里的 gamepad.rs 和 pad.rs。
import views from "../api/fixtures/gamepad.json";
import pads from "../api/fixtures/pad.json";

type Args = Record<string, unknown>;
type Reply = (args: Args) => unknown;

export const READY = views.ready as GamepadView;
export const EASYCON_READY = views.easyconReady as GamepadView;
export const EASYCON_LOST = views.easyconLost as GamepadView;
export const LOST = views.lost as GamepadView;
export const KEYS = pads.keys as PadView;

/** 按 Rust 端的约定回应的假后端。状态全部取自 Rust 生成的样例，测试只改要看的字段。 */
export class FakeBackend {
  gamepad: GamepadView = { ...(views.idle as GamepadView), version: 1 };
  pad: PadView = { ...(pads.closed as PadView), version: 1 };
  /** 按先后记下手柄和悬浮窗的命令，不含启动时取状态的。 */
  readonly calls: [command: string, args: Args][] = [];
  /** 要特别回应的命令。 */
  readonly replies: Record<string, Reply> = {};
  #closeEpoch = 0;

  constructor(window: "main" | "pad" = "main") {
    vi.stubGlobal("isTauri", true);
    mockIPC((command, args) => this.#serve(command, args as Args), { shouldMockEvents: true });
    mockWindows(window);
  }

  names(): string[] {
    return this.calls.map(([command]) => command);
  }
  /** 某个命令每次的参数。 */
  sent(command: string): Args[] {
    return this.calls.filter(([name]) => name === command).map(([, args]) => args);
  }

  setGamepad(patch: Partial<GamepadView>): GamepadView {
    return (this.gamepad = { ...this.gamepad, ...patch, version: this.gamepad.version + 1 });
  }
  push(patch: Partial<GamepadView>): Promise<void> {
    return act(() => emit("gamepad", this.setGamepad(patch)));
  }
  /** 连上一台设备。 */
  ready(patch: Partial<GamepadView> = {}): Promise<void> {
    return this.push({ ...READY, generation: this.gamepad.generation + 1, ...patch });
  }
  setPad(patch: Partial<PadView>): PadView {
    return (this.pad = { ...this.pad, ...patch, version: this.pad.version + 1 });
  }
  pushPad(patch: Partial<PadView>): Promise<void> {
    return act(() => emit("pad", this.setPad(patch)));
  }

  #serve(command: string, args: Args): unknown {
    if (/^(gamepad|pad)_/.test(command) && !/_state$/.test(command)) this.calls.push([command, args]);
    if (command === "show_main") this.calls.push([command, args]);
    const reply = this.replies[command];
    if (reply) return reply(args);
    switch (command) {
      case "get_snapshot":
        return { workspace: { catalog: null, blueprint: null }, editor: { catalog: null, blueprint: null } };
      case "restore_recent":
        return { catalog: false, blueprint: false, pack: null, problems: [] };
      case "read_my_island":
        return { status: "loaded", island: null, added: null };
      case "begin_close_session":
        return ++this.#closeEpoch;
      case "set_unsaved":
      case "mark_unsaved_sync_unknown":
      case "confirm_close_state":
        return undefined;
      case "capture_state":
        return { version: 0, generation: 0, phase: "idle", source: null, error: null, unreleased: false };
      case "capture_sources":
        return [];
      case "gamepad_state":
        return this.gamepad;
      case "gamepad_ports":
        return ["COM12", "COM3"];
      case "gamepad_connect":
        return this.setGamepad({
          connection: "connecting",
          attempt: this.gamepad.attempt + 1,
          device: args.device as GamepadView["device"],
          mode: args.mode as GamepadView["mode"],
          error: null,
        });
      case "gamepad_ended":
        return "firmwareProcessed";
      case "gamepad_begin_modal":
        return 1;
      case "gamepad_end_modal":
        return undefined;
      case "pad_state":
      case "pad_ready":
        return this.pad;
      default:
        return undefined;
    }
  }
}
