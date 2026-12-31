import type { Tile } from "../world/tiles";
import { BUILDING } from "./building";
import { FURNITURE } from "./furniture";
import type { Builder, Roofing } from "./model";
import { OUTDOORS } from "./outdoors";
import { PLANTS } from "./plants";
import { ROOFS } from "./roofs";

// 默认外观，全部由代码生成，不模仿任何具体的游戏模型。
// 除树冠和伞面外都不超出目录尺寸。

export const BUILD = { ...BUILDING, ...ROOFS, ...FURNITURE, ...OUTDOORS, ...PLANTS } satisfies Record<string, Builder>;

export type ShapeKind = keyof typeof BUILD;
/** 立在地上、贴在墙上，还是从顶上垂下来。 */
export type Mount = "floor" | "wall" | "ceiling";
export interface Shape {
  readonly kind: ShapeKind;
  /** 主体的纹理。名称里没写材质时为 null，由颜色决定。 */
  readonly tile: Tile | null;
  /** 屋顶用哪种瓦。 */
  readonly roofing?: Roofing;
  /** 形体和名称对得上。对不上时，有图标就用图标做成立牌。 */
  readonly sure: boolean;
  readonly mount: Mount;
}

const kinds = (...names: ShapeKind[]): ReadonlySet<ShapeKind> => new Set(names);

/** 树冠和伞面可以伸出占地。 */
export const OVERHANGING = kinds("tree", "fruitTree", "fir", "partyTree", "bareTree", "palm", "parasol");
/** 铺瓦的形体。 */
export const ROOFED = kinds("slope", "hip", "valley", "flatRoof", "dormer");
/** 枝叶和花果分开取色的形体。 */
export const LEAFY = kinds(
  "tree", "fruitTree", "fir", "partyTree", "palm", "bush", "flowerBush", "hedge", "flower", "tulip",
  "tallGrass", "grass", "sprout", "sprigs", "pads", "vine", "vineCrop", "rootCrop", "melon", "pot",
);
/** 夜里会亮的形体。 */
export const LUMINOUS = kinds(
  "stoneLantern", "campfire", "streetLamp", "twinLamp", "wallLamp", "hangingLamp", "lamp",
  "litCurb", "litCurbCorner", "litCurbStub",
);
/** 底色浅、另有一种鲜艳颜色的形体，主色取鲜艳的那种：条纹布、屋顶、伞面。 */
export const VIVID = kinds(
  "awning", "parasol", "lounger", "tent", "house", "hut", "pavilion", "counter",
);
