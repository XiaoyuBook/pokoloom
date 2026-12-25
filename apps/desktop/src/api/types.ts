/**
 * 实验性接口：字段随后端调整，暂不承诺兼容。
 * 与 `src-tauri/src/view.rs`、`src-tauri/src/main.rs` 一一对应，
 * `fixtures/` 由 Rust 测试生成，两边不一致时测试会失败。
 */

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
