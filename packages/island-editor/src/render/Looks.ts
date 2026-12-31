import { type BufferGeometry, Color, type Material, MeshStandardMaterial } from "three";
import {
  type Pixels,
  type Placeable,
  cubeFaces,
  dominantColor,
  iconOutline,
  isBlock,
  isUnit,
  plantColors,
  vividColor,
} from "../core";
import { Arrivals } from "./Arrivals";
import type { MeshPart } from "./Batch";
import { chamferBox } from "./chamferBox";
import { type AssetPack, fitModel } from "./packLoader";
import {
  LEAFY,
  LUMINOUS,
  type Shape,
  VIVID,
  buildShape,
  defaultAccent,
  defaultColor,
  shapeKey,
  shapeOf,
  solid,
} from "./shapes";
import { SKIN_SIDE, type Skins } from "./Skins";
import { STANDEE_MARGIN, standee, standeeSkin } from "./standee";
import { type Lamp, lampAtop, lampIn } from "./world/lamps";
import { type Ghost, dressed } from "./world/propMaterial";
import type { Stage } from "./world/stage";

/** 一种物件画成什么样。 */
export interface Look {
  /** 相同 key 的物件合成一批绘制。 */
  readonly key: string;
  readonly parts: readonly MeshPart[];
  /** 形体与 `parts` 相同，用于还没放下的预览。 */
  readonly ghost: readonly MeshPart[];
  readonly color: Color;
  /** 花果等点缀部分的颜色。 */
  readonly accent: Color;
  /** 图标贴图的层号加一，0 表示没有。 */
  readonly skin: number;
  /** 夜里从哪里发光、照多远，不发光时为 null。 */
  readonly lamp: Lamp | null;
  /** 涂装能不能盖住贴图。立牌的图案不能盖。 */
  readonly paintable: boolean;
  /** 是否依赖默认形体缓存（可在低面数/高面数模式之间切换）。 */
  readonly simplifiable?: boolean;
}

interface Tools {
  readonly stage: Stage;
  readonly skins: Skins;
  /** 生成的形体共用的材质，以及它的预览版本。 */
  readonly prop: Material;
  readonly ghostProp: Material;
  readonly ghost: Ghost;
}

/**
 * 决定每种物件的外观，依次尝试：素材包给的模型、贴图或颜色；图标包里的图标；自带的默认形体。
 * 图标读到之前先用默认外观，读到后通过 `onChange` 通知。
 */
export class Looks {
  readonly #tools: Tools;
  readonly #looks = new Map<string, Look>();
  readonly #shapes = new Map<string, BufferGeometry>();
  readonly #lamps = new WeakMap<BufferGeometry, Lamp | null>();
  readonly #icons: Arrivals<{ pixels: Pixels; color: Color | null }>;
  readonly #placeables = new Map<string, Placeable>();
  /** 当前素材包里已写入贴图阵列的方块图标层号，切换高低面数时复用而不重复占槽。 */
  readonly #skinLayers = new Map<string, number>();
  #pack: AssetPack | null = null;
  #simple = false;
  /** 为当前素材包建的几何体与材质，换包时释放。 */
  #owned: { dispose(): void }[] = [];

  constructor(tools: Tools, onChange: (placeableIds: ReadonlySet<string>) => void) {
    this.#tools = tools;
    this.#icons = new Arrivals((assetKeys) => {
      const changed = new Set<string>();
      for (const [id, { assetKey }] of this.#placeables) {
        if (assetKeys.has(assetKey) && this.#looks.delete(id)) changed.add(id);
      }
      onChange(changed);
    });
  }

  /** 换素材包。已经画出来的外观全部作废，调用前先把用到它们的画面清掉。 */
  use(pack: AssetPack | null): void {
    this.#pack = pack;
    this.#release();
    const icons = pack?.icons;
    this.#icons.use(
      icons
        ? async (assetKey) => {
            const pixels = await icons.pixels(assetKey);
            if (!pixels) return null;
            const color = dominantColor(pixels);
            return { pixels, color: color === null ? null : new Color(color) };
          }
        : null,
    );
  }

  of(p: Placeable): Look {
    let look = this.#looks.get(p.id);
    if (!look) {
      look = this.#fromPack(p) ?? this.#fromIcon(p) ?? this.#plain(p, shapeOf(p));
      this.#looks.set(p.id, look);
      this.#placeables.set(p.id, p);
    }
    return look;
  }

  get simple(): boolean {
    return this.#simple;
  }

  /** 切换默认形体的高低面数模式。仅清掉可简化的外观条目，保留图标贴图与素材包资源。 */
  setSimple(simple: boolean): boolean {
    if (this.#simple === simple) return false;
    this.#simple = simple;
    for (const [id, look] of this.#looks) {
      if (look.simplifiable) this.#looks.delete(id);
    }
    return true;
  }

  dispose(): void {
    this.#icons.use(null);
    this.#release();
    for (const shape of this.#shapes.values()) shape.dispose();
  }

  #release(): void {
    this.#looks.clear();
    this.#placeables.clear();
    this.#skinLayers.clear();
    this.#tools.skins.clear();
    for (const o of this.#owned) o.dispose();
    this.#owned = [];
  }

  #fromPack(p: Placeable): Look | null {
    const asset = this.#pack?.assets.get(p.assetKey);
    if (!asset) return null;
    const color = asset.color === undefined ? null : new Color(asset.color);
    if (asset.model) {
      const parts = fitModel(asset.model, p.size);
      return parts.length > 0 ? this.#dress(`model:${p.id}`, parts, color) : null;
    }
    if (!asset.texture) return this.#plain(p, shapeOf(p), color ?? undefined);
    const { x, y, z } = p.size;
    const geometry = chamferBox([x, y, z], [0, y / 2, 0], 0.04);
    const material = new MeshStandardMaterial({ map: asset.texture, roughness: 0.85 });
    this.#owned.push(material);
    return this.#dress(`texture:${p.id}`, [{ geometry, material }], color);
  }

  #fromIcon(p: Placeable): Look | null {
    const icon = this.#icons.get(p.assetKey);
    if (!icon) return null;
    const { pixels } = icon;
    const shape = shapeOf(p);
    const vivid = VIVID.has(shape.kind) ? vividColor(pixels) : null;
    const color = vivid ? new Color(vivid) : (icon.color ?? defaultColor(p));
    if (LEAFY.has(shape.kind) && shape.sure) {
      const { leaf, bloom } = plantColors(pixels);
      return this.#plain(p, shape, leaf ? new Color(leaf) : color, bloom ? new Color(bloom) : undefined);
    }
    const faces = isUnit(p) || isBlock(p) ? cubeFaces(pixels, SKIN_SIDE) : null;
    if (faces) {
      let layer: number | null = this.#skinLayers.get(p.assetKey) ?? null;
      if (layer === null) {
        layer = this.#tools.skins.add([faces.side, faces.top]);
        if (layer !== null) this.#skinLayers.set(p.assetKey, layer);
      }
      if (layer !== null) {
        const block = this.#plain(p, { ...shape, kind: "block", tile: "plain" }, WHITE);
        return { ...block, skin: layer + 1 };
      }
    }
    if (!shape.sure) {
      const outline = iconOutline(pixels, STANDEE_MARGIN * Math.max(pixels.width, pixels.height));
      const layer = outline.length > 0 ? this.#tools.skins.add([standeeSkin(pixels)]) : null;
      if (layer !== null) {
        const geometry = standee(outline, pixels, p.size, shape.mount);
        this.#owned.push(geometry);
        const look = this.#shaped(`standee:${p.id}`, geometry, color, WHITE);
        const lamp = LUMINOUS.has(shape.kind) ? lampAtop(p.size) : null;
        return { ...look, lamp, skin: layer + 1, paintable: false };
      }
    }
    return this.#plain(p, shape, color);
  }

  #plain(p: Placeable, shape: Shape, color = defaultColor(p), accent = defaultAccent(p)): Look {
    const body = solid(shape, color);
    const key = shapeKey(body, p.size, this.#simple);
    let geometry = this.#shapes.get(key);
    if (!geometry) {
      geometry = buildShape(body, p.size, this.#simple);
      this.#shapes.set(key, geometry);
    }
    return { ...this.#shaped(key, geometry, color, accent), simplifiable: true };
  }
  #shaped(key: string, geometry: BufferGeometry, color: Color, accent: Color): Look {
    const { prop, ghostProp } = this.#tools;
    return {
      key,
      parts: [{ geometry, material: prop }],
      ghost: [{ geometry, material: ghostProp }],
      color,
      accent,
      skin: 0,
      lamp: this.#lampIn(geometry),
      paintable: true,
    };
  }
  #lampIn(geometry: BufferGeometry): Lamp | null {
    let lamp = this.#lamps.get(geometry);
    if (lamp === undefined) this.#lamps.set(geometry, (lamp = lampIn(geometry)));
    return lamp;
  }
  /** 素材包自带材质的外观。 */
  #dress(key: string, parts: readonly MeshPart[], color: Color | null): Look {
    const { stage, ghost } = this.#tools;
    const wear = (faded?: Ghost) =>
      parts.map(({ geometry, material }) => {
        const worn = dressed(material, stage, faded);
        this.#owned.push(worn);
        return { geometry, material: worn };
      });
    this.#owned.push(...parts.map((part) => part.geometry));
    return {
      key,
      parts: wear(),
      ghost: wear(ghost),
      color: color ?? WHITE,
      accent: WHITE,
      skin: 0,
      lamp: null,
      paintable: true,
    };
  }
}

const WHITE = new Color(1, 1, 1);
