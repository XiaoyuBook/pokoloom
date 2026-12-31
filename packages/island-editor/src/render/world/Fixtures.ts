import {
  type BufferGeometry,
  Color,
  Group,
  InstancedBufferAttribute,
  InstancedMesh,
  type Material,
  Matrix4,
  Vector3,
} from "three";
import type { Terrain, TerrainObject } from "../../core";
import { BUILD, type ShapeKind, buildShape, solid } from "../shapes";
import { FENCES, SOLO } from "./objectShapes";

const WHITE = new Color("#ffffff");
/**
 * 总面数超过 `HEAVY` 的按这么大的方块区域分批，画面以外的整批跳过。
 * 其余的不分：多一次绘制比多画几个面更费时。
 */
const REGION = 32;
const HEAVY = 6000;
/** 矮小的草木只画镜头对着的地方周围这么远，再远只有几个像素。 */
const SMALL_REACH = 36;
const ROOFS: ReadonlySet<string> = new Set(["slope", "hip", "valley", "flatRoof"]);

/** 相邻且同高的同种栅栏之间要连横杆。返回横杆的起点和方向，每一对只算一次。 */
export function rails(objects: readonly TerrainObject[]): { from: TerrainObject; south: boolean }[] {
  const id = ({ look, at }: TerrainObject, dx = 0, dz = 0) => `${look},${at.x + dx},${at.y},${at.z + dz}`;
  const there = new Set(objects.map((o) => id(o)));
  return objects.flatMap((from) => [
    ...(there.has(id(from, 1, 0)) ? [{ from, south: false }] : []),
    ...(there.has(id(from, 0, 1)) ? [{ from, south: true }] : []),
  ]);
}

/** 这种样子会不会画。 */
export const drawn = (look: string): boolean =>
  Object.hasOwn(FENCES, look) || Object.hasOwn(SOLO, look) || Object.hasOwn(BUILD, look);

/**
 * 默认岛上原有的物件。规划物件压到它们时照样画着：那里在你岛上很可能真有东西，
 * 不能像示意用的草木那样自动让开。
 */
export class Fixtures {
  readonly group = new Group();
  readonly #owned: { dispose(): void }[] = [];
  readonly #small = new Group();

  constructor({ objects }: Terrain, material: Material) {
    this.group.add(this.#small);
    const batches = Map.groupBy(objects, ({ look, size, color }) => `${look} ${size.x} ${size.y} ${size.z} ${color}`);
    for (const items of batches.values()) this.#batch(items, material);
  }

  /** 矮小的草木只画镜头对着的地方附近的，看全岛时（`target` 为 null）不画。 */
  look(target: { readonly x: number; readonly z: number } | null): void {
    this.#small.visible = target !== null;
    if (!target) return;
    for (const mesh of this.#small.children as InstancedMesh[]) {
      const { center, radius } = mesh.boundingSphere!;
      mesh.visible = Math.hypot(center.x - target.x, center.z - target.z) < radius + SMALL_REACH;
    }
  }

  #batch(items: readonly TerrainObject[], material: Material): void {
    const { look, size, color } = items[0]!;
    const own = color === null ? WHITE : new Color(color);
    const add = (geometry: BufferGeometry, places: Matrix4[], small = false, dye = WHITE) => {
      this.#owned.push(geometry);
      if (places.length === 0) return;
      // 点缀色用主色，其余两项为 0：不弹、没有图标贴图。每件都一样，各区共用。
      const info = new Float32Array(places.length * 3).map((_, i) => (i % 3 === 2 ? dye.getHex() : 0));
      geometry.setAttribute("info", new InstancedBufferAttribute(info, 3));
      const faces = (geometry.index ?? geometry.getAttribute("position")).count / 3;
      const heavy = faces * places.length > HEAVY;
      const region = ({ elements: e }: Matrix4) =>
        heavy && `${Math.floor(e[12]! / REGION)},${Math.floor(e[14]! / REGION)}`;
      for (const near of Map.groupBy(places, region).values()) {
        const mesh = new InstancedMesh(geometry, material, near.length);
        mesh.castShadow = !small;
        mesh.receiveShadow = true;
        near.forEach((matrix, i) => {
          mesh.setMatrixAt(i, matrix);
          mesh.setColorAt(i, dye);
        });
        mesh.computeBoundingSphere();
        this.#owned.push(mesh);
        (small ? this.#small : this.group).add(mesh);
      }
    };
    // 记下的是正面靠左的一格，其余往右、往后排。
    const middle = ({ at, turn }: TerrainObject) =>
      new Matrix4()
        .makeTranslation(at.x + 0.5, at.y, at.z + 0.5)
        .multiply(new Matrix4().makeRotationY((turn * Math.PI) / 2))
        .multiply(new Matrix4().makeTranslation((size.x - 1) / 2, 0, (1 - size.z) / 2));

    if (Object.hasOwn(FENCES, look)) {
      const { post, rail } = FENCES[look]!;
      const spot = ({ at }: TerrainObject) => new Matrix4().makeTranslation(at.x + 0.5, at.y, at.z + 0.5);
      add(post(), items.map(spot), false, own);
      add(
        rail(),
        rails(items).map(({ from, south }) => spot(from).multiply(new Matrix4().makeRotationY(south ? -Math.PI / 2 : 0))),
        false,
        own,
      );
    } else if (Object.hasOwn(SOLO, look)) {
      const { build, loose, small } = SOLO[look]!;
      const vary = ({ at }: TerrainObject) => (((at.x * 73 + at.z * 151) % 17) / 17 - 0.5) * loose;
      add(
        build(size),
        items.map((o) =>
          middle(o)
            .multiply(new Matrix4().makeRotationY(vary(o) * 0.7))
            .scale(new Vector3().setScalar(1 + vary(o) * 0.16)),
        ),
        small,
        own,
      );
    } else if (Object.hasOwn(BUILD, look)) {
      // 其余沿用物件的默认形体。
      const dye = new Color(color ?? "#d8a86e");
      const shape = { kind: look as ShapeKind, tile: null, sure: true, mount: "floor" } as const;
      add(
        buildShape(solid(ROOFS.has(look) ? { ...shape, roofing: "slab" } : shape, dye), size, "all"),
        items.map(middle),
        false,
        dye,
      );
    }
  }

  dispose(): void {
    for (const o of this.#owned) o.dispose();
  }
}
