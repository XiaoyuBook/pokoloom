import { type Rotation, type Vec3, ROTATIONS, vec } from "./geometry";

/** 编辑器用到的物件信息。尺寸与旋转许可只取自素材目录。 */
export interface Placeable {
  readonly id: string;
  readonly assetKey: string;
  readonly name: string;
  readonly category: string;
  /** 0° 时的尺寸。 */
  readonly size: Vec3;
  readonly boundsByRotation: Readonly<Record<Rotation, Vec3>>;
  /** 目录未核实旋转许可时为 null：可以规划，但不能自动施工。 */
  readonly allowedRotations: readonly Rotation[] | null;
  readonly paintParts: readonly number[];
  readonly patternParts: readonly number[];
}

export interface Catalog {
  readonly id: string;
  readonly version: string;
  readonly placeables: ReadonlyMap<string, Placeable>;
}

interface RawDimensions {
  width: number;
  height: number;
  depth: number;
}
/** `catalog.json` 中本组件读取的字段。 */
export interface CatalogJson {
  schema_version: string;
  catalog_id: string;
  catalog_version: string;
  coordinate_system: { rotation_axis: string };
  placeables: {
    id: string;
    asset_key: string;
    names: { zh: string };
    category: string | null;
    disambiguation: string | null;
    dimensions: RawDimensions;
    rotation: {
      allowed_rotations: number[] | null;
      bounds_by_deg: Record<string, RawDimensions>;
    };
    paint_parts: number[];
    pattern_parts: number[];
  }[];
}

const toVec = (d: RawDimensions): Vec3 => vec(d.width, d.height, d.depth);

/** 转换已由 loom_core 校验过的目录。这里只核对版本与坐标约定，不重复整套校验。 */
export function readCatalog(json: CatalogJson): Catalog {
  if (json.schema_version !== "1.0.0" || json.coordinate_system.rotation_axis !== "y_cw") {
    throw new Error("素材目录的版本或坐标约定不受支持");
  }
  const placeables = new Map<string, Placeable>();
  for (const p of json.placeables) {
    const bounds = (deg: Rotation) => toVec(p.rotation.bounds_by_deg[deg]!);
    placeables.set(p.id, {
      id: p.id,
      assetKey: p.asset_key,
      name: p.disambiguation ? `${p.names.zh}（${p.disambiguation}）` : p.names.zh,
      category: p.category ?? "未分类",
      size: toVec(p.dimensions),
      boundsByRotation: { 0: bounds(0), 90: bounds(90), 180: bounds(180), 270: bounds(270) },
      allowedRotations: p.rotation.allowed_rotations as Rotation[] | null,
      paintParts: p.paint_parts,
      patternParts: p.pattern_parts,
    });
  }
  return { id: json.catalog_id, version: json.catalog_version, placeables };
}

export function rotationAllowed(p: Placeable, rotation: Rotation): boolean {
  return p.allowedRotations === null || p.allowedRotations.includes(rotation);
}

/** 从当前角度出发的下一个可用角度；只有一个可用角度时返回原角度。 */
export function nextRotation(p: Placeable, rotation: Rotation, direction: 1 | -1): Rotation {
  const options = p.allowedRotations ?? ROTATIONS;
  const at = options.indexOf(rotation);
  if (at < 0) return options[0] ?? 0;
  return options[(at + direction + options.length) % options.length]!;
}

export const isUnit = (p: Placeable): boolean => p.size.x === 1 && p.size.y === 1 && p.size.z === 1;
/** 是不是方块。目录里方块的分类不止一种写法，以“方块”结尾的都算（方块、自然方块）。 */
export const isBlock = (p: Pick<Placeable, "category">): boolean => p.category.endsWith("方块");
