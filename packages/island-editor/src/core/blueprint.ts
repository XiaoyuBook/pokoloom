import type { Box, Rotation, Vec3 } from "./geometry";
import { ROTATIONS, vec } from "./geometry";
import { parseStrictJson } from "./strictJson";

// Blueprint JSON 1.0.0 的磁盘格式，字段与顺序对应 crates/loom_core/src/blueprint.rs。

export interface PointJson {
  width_x: number;
  height_y: number;
  depth_z: number;
}
export interface BoxJson {
  min: PointJson;
  size: PointJson;
}
export interface Paint {
  part: number;
  color?: string;
  pattern?: string;
}
export interface FillJson {
  placeable_id: string;
  bounds: BoxJson;
  rotation_deg: Rotation;
  paint: Paint[];
}
export interface EntityJson {
  uid: string;
  placeable_id: string;
  at: PointJson;
  rotation_deg: Rotation;
  paint: Paint[];
  attach?: { entity_uid: string; socket: string };
  fine_offset?: PointJson;
  support_entity_uid?: string;
}
export type ZoneKind = "keep" | "place" | "must_be_empty";
export interface ZoneJson {
  kind: ZoneKind;
  bounds: BoxJson;
}
export interface BlueprintJson {
  schema_version: "1.0.0";
  catalog_ref: { catalog_id: string; catalog_version: string };
  bounds: BoxJson;
  anchor?: PointJson;
  fills: FillJson[];
  entities: EntityJson[];
  zones: ZoneJson[];
}

export class BlueprintError extends Error {
  constructor(
    readonly path: string,
    message: string,
  ) {
    super(`${message}（位置：${path}）`);
    this.name = "BlueprintError";
  }
}

export const pointJson = (v: Vec3): PointJson => ({ width_x: v.x, height_y: v.y, depth_z: v.z });
export const boxJson = (b: Box): BoxJson => ({ min: pointJson(b.min), size: pointJson(b.size) });
export const fromPoint = (p: PointJson): Vec3 => vec(p.width_x, p.height_y, p.depth_z);
export const fromBox = (b: BoxJson): Box => ({ min: fromPoint(b.min), size: fromPoint(b.size) });

const U32_MAX = 0xffff_ffff;
const ID = /^[a-z0-9][a-z0-9._-]*$/;
const UID = /^[A-Za-z0-9._-]+$/;
export const MAX_UID_BYTES = 128;
const COLOR = /^#[0-9a-fA-F]{6}$/;
// 与 loom_core 的红线相同：禁止网址和媒体文件引用。
const MEDIA =
  /\.(?:png|jpg|jpeg|webp|gif|svg|bmp|ico|glb|gltf|obj|fbx|dae|mp4|webm|wav|mp3|ogg)(?![_\p{Alphabetic}\p{N}])/u;

type Fields = Record<string, unknown>;

function object(value: unknown, path: string, required: string[], optional: string[] = []): Fields {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new BlueprintError(path, "应为对象");
  }
  const keys = Object.keys(value);
  const missing = required.find((k) => !Object.hasOwn(value, k));
  if (missing) throw new BlueprintError(path, `缺少字段 ${missing}`);
  const extra = keys.find((k) => !required.includes(k) && !optional.includes(k));
  if (extra !== undefined) throw new BlueprintError(path, `不认识的字段 ${extra}`);
  return value as Fields;
}

function text(value: unknown, path: string, pattern?: RegExp): string {
  if (typeof value !== "string" || (pattern && !pattern.test(value))) {
    throw new BlueprintError(path, "文字内容不符合格式");
  }
  const lower = value.replace(/[A-Z]/g, (c) => c.toLowerCase());
  if (/https?:\/\//.test(lower) || MEDIA.test(lower)) {
    throw new BlueprintError(path, "蓝图不能包含网址或媒体文件名");
  }
  // 孤立代理项写回 JSON 后会被 loom_core 拒绝。
  if (/\p{Surrogate}/u.test(value)) throw new BlueprintError(path, "包含无效的 Unicode 字符");
  return value;
}

function integer(value: unknown, path: string, min: number, max = U32_MAX): number {
  if (!Number.isInteger(value) || (value as number) < min || (value as number) > max) {
    throw new BlueprintError(path, `应为 ${min} 到 ${max} 的整数`);
  }
  // 统一 -0，避免写出后语义不明。
  return (value as number) + 0;
}

function list<T>(value: unknown, path: string, read: (v: unknown, path: string) => T): T[] {
  if (!Array.isArray(value)) throw new BlueprintError(path, "应为数组");
  return value.map((v, i) => read(v, `${path}[${i}]`));
}

function point(value: unknown, path: string, min = 0, max = U32_MAX): PointJson {
  const o = object(value, path, ["width_x", "height_y", "depth_z"]);
  return {
    width_x: integer(o.width_x, `${path}.width_x`, min, max),
    height_y: integer(o.height_y, `${path}.height_y`, min, max),
    depth_z: integer(o.depth_z, `${path}.depth_z`, min, max),
  };
}

function box(value: unknown, path: string): BoxJson {
  const o = object(value, path, ["min", "size"]);
  const result = { min: point(o.min, `${path}.min`), size: point(o.size, `${path}.size`, 1) };
  for (const k of ["width_x", "height_y", "depth_z"] as const) {
    if (result.min[k] + result.size[k] > U32_MAX) throw new BlueprintError(path, "坐标过大");
  }
  return result;
}

function rotation(value: unknown, path: string): Rotation {
  if (!ROTATIONS.includes(value as Rotation)) {
    throw new BlueprintError(path, "角度只能是 0、90、180 或 270");
  }
  return value as Rotation;
}

function paint(value: unknown, path: string): Paint[] {
  const seen = new Set<number>();
  return list(value, path, (v, p) => {
    const o = object(v, p, ["part"], ["color", "pattern"]);
    const part = integer(o.part, `${p}.part`, 1);
    if (seen.has(part)) throw new BlueprintError(p, "涂装部位重复");
    seen.add(part);
    if (!("color" in o) && !("pattern" in o)) throw new BlueprintError(p, "涂装缺少颜色或图案");
    return {
      part,
      ...("color" in o && { color: text(o.color, `${p}.color`, COLOR) }),
      ...("pattern" in o && { pattern: text(o.pattern, `${p}.pattern`, /./su) }),
    };
  });
}

/** 检查文件结构。占格、越界和目录匹配由 `Plan.fromBlueprint` 检查。 */
export function parseBlueprint(source: string): BlueprintJson {
  const raw = parseStrictJson(source, (message) => new BlueprintError("$", message), {
    strictIntegers: true,
  });
  return readBlueprint(raw);
}

/** Validate an already decoded blueprint received over a trusted IPC boundary.
 * Keeping this separate avoids serialising the same blueprint just to reopen it. */
export function readBlueprint(raw: unknown): BlueprintJson {
  const root = object(
    raw,
    "$",
    ["schema_version", "catalog_ref", "bounds", "fills", "entities", "zones"],
    ["anchor"],
  );
  if (root.schema_version !== "1.0.0") {
    throw new BlueprintError("schema_version", "只支持 1.0.0 版本的蓝图");
  }
  const ref = object(root.catalog_ref, "catalog_ref", ["catalog_id", "catalog_version"]);
  return {
    schema_version: "1.0.0",
    catalog_ref: {
      catalog_id: text(ref.catalog_id, "catalog_ref.catalog_id", ID),
      catalog_version: text(ref.catalog_version, "catalog_ref.catalog_version", /./su),
    },
    bounds: box(root.bounds, "bounds"),
    ...("anchor" in root && { anchor: point(root.anchor, "anchor") }),
    fills: list(root.fills, "fills", (v, p) => {
      const o = object(v, p, ["placeable_id", "bounds"], ["rotation_deg", "paint"]);
      return {
        placeable_id: text(o.placeable_id, `${p}.placeable_id`),
        bounds: box(o.bounds, `${p}.bounds`),
        rotation_deg: "rotation_deg" in o ? rotation(o.rotation_deg, `${p}.rotation_deg`) : 0,
        paint: "paint" in o ? paint(o.paint, `${p}.paint`) : [],
      };
    }),
    entities: list(root.entities, "entities", (v, p) => {
      const o = object(
        v,
        p,
        ["uid", "placeable_id", "at", "rotation_deg"],
        ["paint", "attach", "fine_offset", "support_entity_uid"],
      );
      const attach =
        "attach" in o ? object(o.attach, `${p}.attach`, ["entity_uid", "socket"]) : null;
      return {
        uid: boundedUid(o.uid, `${p}.uid`),
        placeable_id: text(o.placeable_id, `${p}.placeable_id`),
        at: point(o.at, `${p}.at`),
        rotation_deg: rotation(o.rotation_deg, `${p}.rotation_deg`),
        paint: "paint" in o ? paint(o.paint, `${p}.paint`) : [],
        ...(attach && {
          attach: {
            entity_uid: boundedUid(attach.entity_uid, `${p}.attach.entity_uid`),
            socket: text(attach.socket, `${p}.attach.socket`),
          },
        }),
        ...("fine_offset" in o && {
          fine_offset: point(o.fine_offset, `${p}.fine_offset`, -0x8000_0000, 0x7fff_ffff),
        }),
        ...("support_entity_uid" in o && {
          support_entity_uid: boundedUid(o.support_entity_uid, `${p}.support_entity_uid`),
        }),
      };
    }),
    zones: list(root.zones, "zones", (v, p) => {
      const o = object(v, p, ["kind", "bounds"]);
      if (o.kind !== "keep" && o.kind !== "place" && o.kind !== "must_be_empty") {
        throw new BlueprintError(`${p}.kind`, "不认识的区域类型");
      }
      return { kind: o.kind, bounds: box(o.bounds, `${p}.bounds`) };
    }),
  };
}

export const writeBlueprint = (b: BlueprintJson): string => `${JSON.stringify(b, null, 2)}\n`;

function boundedUid(value: unknown, path: string): string {
  const result = text(value, path, UID);
  if (new TextEncoder().encode(result).byteLength > MAX_UID_BYTES) {
    throw new BlueprintError(path, `uid length exceeds ${MAX_UID_BYTES} bytes`);
  }
  return result;
}
