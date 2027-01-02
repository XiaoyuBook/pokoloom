/**
 * 实验性接口：字段随后端调整，暂不承诺兼容。
 * 与 `src-tauri/src/` 里的 `view.rs`、`shell.rs`、`island.rs`、`gamepad.rs`、`pad.rs` 一一对应，
 * `fixtures/` 由 Rust 测试生成，两边不一致时测试会失败。
 */

import type {
  ControlMode,
  ControllerButton,
  ControllerState,
  PadState,
  ReleaseReport,
  StickPosition,
  StopResult,
} from "@pokoloom/virtual-gamepad";
import type { BlueprintJson, CatalogJson } from "@pokoloom/island-editor/core";

/** 依次为 宽 x、高 y、深 z。 */
export type Triple = [number, number, number];

export interface Workspace {
  catalog: CatalogView | null;
  blueprint: BlueprintView | null;
}

/** 界面显示的内容，以及编辑器所用的同一份原始数据。 */
export interface Snapshot {
  workspace: Workspace;
  editor: EditorSource;
}

/** 字段与磁盘上的素材目录、蓝图格式相同。 */
export interface EditorSource {
  catalog: CatalogJson | null;
  blueprint: BlueprintJson | null;
}

export interface CatalogView {
  fileName: string;
  catalogId: string;
  catalogVersion: string;
  recipeCount: number;
  entries: CatalogEntry[];
}

export interface CatalogEntry {
  id: string;
  /** 素材包按它对应外观和图标。 */
  assetKey: string;
  name: string;
  disambiguation: string | null;
  category: string | null;
  acquisitionStatus: string;
  /** 为 null 时是物品，不能摆放。 */
  placeable: { size: Triple; autoBuildSupported: boolean; verification: string } | null;
}

export interface BlueprintView {
  fileName: string;
  catalogId: string;
  catalogVersion: string;
  bounds: { min: Triple; size: Triple };
  fillCount: number;
  entityCount: number;
  zoneCount: number;
  materialCount: number;
  materials: Material[];
  /** 数量多时只含前一部分，总数以三个 count 为准。 */
  parts: Part[];
  check: Check;
}

export interface Material {
  placeableId: string;
  name: string | null;
  /** 十进制整数，可能超出安全整数范围。 */
  quantity: string;
}

export type PartKind = "fill" | "entity" | "zone_keep" | "zone_place" | "zone_must_be_empty";

export interface Part {
  kind: PartKind;
  label: string;
  min: Triple;
  /** 目录不匹配时，实体尺寸未知。 */
  size: Triple | null;
  placeableId: string | null;
  name: string | null;
  rotationDeg: number | null;
}

export type Check =
  | { state: "not_checked" }
  | {
      state: "checked";
      catalogMatches: boolean;
      level: "hardware_auto_build" | "offline_sample" | "view_only";
      reasons: string[];
      /** Exact loom_core diagnostic total; bounded below Number.MAX_SAFE_INTEGER by the 32 MiB input limit. */
      errorCount: number;
      /** 错误多时只含前一部分，总数以 errorCount 为准。 */
      errors: Issue[];
    };

export interface Issue {
  code: string;
  path: string;
  detail: string;
}

export interface Failure {
  /** 没有涉及具体文件时为空。 */
  fileName: string;
  code: string;
  detail: string;
}

export type OpenOutcome =
  | { status: "opened"; snapshot: Snapshot }
  | { status: "cancelled" }
  | { status: "failed"; failure: Failure };

export type SaveOutcome =
  | { status: "saved"; workspace: Workspace }
  | { status: "cancelled" }
  | { status: "failed"; failure: Failure };

export type FileKind = "catalog" | "blueprint";

/** 并入一份扫描结果后的变化，单位为格。 */
export interface AddedCells {
  filled: number;
  confirmed: number;
  conflicts: number;
  /** 与手动改正不符、没有采用的。 */
  keptCorrections: number;
}

export type IslandOutcome =
  /** `island` 是岛模型文件的内容，没有用户数据时为 null。`added` 只在并入扫描结果后有。 */
  | { status: "loaded"; island: string | null; added: AddedCells | null }
  | { status: "cancelled" }
  | { status: "failed"; failure: Failure };

/** 搭或拆一遍：步数、方块数、预计秒数和预计耗去的能量（百分点）。与 `pokoloom-build fly-plan` 打印的相同。 */
export interface PhaseFigures {
  steps: number;
  blocks: number;
  seconds: number;
  energy: number;
}

/** 整栋落位的施工计划。只是估算，后端不为它连接任何设备。 */
export type PlanOutcome =
  /** `at`、`start` 是换算出来的 `--at` 与 `--start`，场地坐标。 */
  | { status: "planned"; build: PhaseFigures; demolish: PhaseFigures; at: [number, number]; start: [number, number] }
  /** 放不下、蓝图搭不了，或落位与现在的岛模型对不上。 */
  | { status: "refused"; reason: string }
  | { status: "failed"; failure: Failure };

/**
 * 选一张要整栋落位的蓝图。`refused` 是施工规划搭不了它。
 * `at` 是施工规划给它选的初始位置（占地最西、最北一格）。`search` 说明有没有选到：
 * `found` 选到了；`nowhere` 自己的岛数据里没有放得下的地方；`gave_up` 有占地放得下的地方，
 * 但在工作量上限以内没有找到规划得出来的，没有代选。后两种 `at` 为 null。
 */
export type BuildingOutcome =
  | {
      status: "picked";
      blueprint: string;
      at: { east: number; south: number } | null;
      search: "found" | "nowhere" | "gave_up";
    }
  | { status: "refused"; reason: string }
  | { status: "cancelled" }
  | { status: "failed"; failure: Failure };

export type PlacementSaved = { status: "saved" } | { status: "cancelled" } | { status: "failed"; failure: Failure };

/** 恢复上次内容的结果。目录和蓝图要用 `getSnapshot` 取，素材包给出读取用的编号。 */
export interface Restored {
  /** 后端现在有没有打开的素材目录。 */
  catalog: boolean;
  /** 后端现在有没有打开的蓝图。 */
  blueprint: boolean;
  pack: number | null;
  problems: { kind: FileKind | "pack"; failure: Failure }[];
}

export type DeviceKind = "twinjoy" | "easycon" | "simulatedTwinjoy" | "simulatedEasycon";

export interface Capabilities {
  buttons: ControllerButton[];
  modes: ControlMode[];
  hostActions: string[];
  holdsOnLinkLoss: boolean;
  /** 松键最多能确认到哪一步。 */
  bestRelease: StopResult;
  unsupportedReason: string | null;
}

/** 输入设备的状态，由 Rust 端推送，按着键时每秒几十次。端口名只在 `unreleased` 里有。 */
export interface GamepadView {
  /** 随每次变化增大，用来丢弃迟到的旧状态。 */
  version: number;
  connection: ControllerState["connection"];
  /** 每次发起连接递增，用于配对本次连接尝试的结果。 */
  attempt: number;
  generation: number;
  mode: ControlMode;
  device: DeviceKind | null;
  /** 只在已连接时有。 */
  capabilities: Capabilities | null;
  /** 设备不报告时为空，不代表主机没有连接。 */
  host: HostLink | null;
  /** 最后写给设备的输入，只在已连接时有。摇杆为千分之几。 */
  held: { buttons: ControllerButton[]; left: StickPosition; right: StickPosition; pointerAsleep: boolean } | null;
  operating: boolean;
  occupied: boolean;
  release: (ReleaseReport & { device: DeviceKind }) | null;
  /** 固件没有回报过松键的开发板，不论后来又连了什么。`latest` 就是上面这一次。 */
  unreleased: (Omit<ReleaseReport, "generation"> & { port: string; device: DeviceKind; latest: boolean })[];
  error: string | null;
}

/** 悬浮手柄的状态，由 Rust 端推送。 */
export interface PadView extends PadState {
  version: number;
  /** 每次变化时，悬浮窗都要回应一次，说明它还在正常显示。 */
  beat: number;
}

/** 设备上次报告的主机连接。 */
export interface HostLink {
  leftReady: boolean;
  rightReady: boolean;
  paused: boolean;
  waking: boolean;
  grip: "left" | "both" | "right" | null;
  pairing: boolean;
}

export type SourceKind = "obsWindow" | "mediaFoundation" | "directShow" | "testPattern";

/** 采集画面的状态，由 Rust 端推送。不含设备名和窗口标题。 */
export interface CaptureView {
  version: number;
  /** 每次开始加一。 */
  generation: number;
  phase: "idle" | "opening" | "waiting" | "live" | "stalled" | "stopping" | "failed";
  source: SourceKind | null;
  error: string | null;
  /** 有设备没有及时释放，可能仍被本软件占用。 */
  unreleased: boolean;
}

export interface SourceGroup {
  kind: SourceKind;
  /** `id` 每次列出都会换新。 */
  items: { id: number; name: string }[];
  failed: boolean;
}
