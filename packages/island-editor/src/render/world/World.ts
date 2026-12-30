import { type DataArrayTexture, Group, type Material, Mesh, Vector3 } from "three";
import type { Terrain } from "../../core";
import { Greenery } from "./Greenery";
import { Sky } from "./Sky";
import { Water } from "./Water";
import type { Daylight } from "./light";
import type { Stage } from "./stage";
import { cutGeometry, terrainGeometries } from "./terrainGeometry";
import { SurveyMarks } from "./SurveyMarks";
import { surveyTexture, terrainMaterial } from "./terrainMaterial";

/** 太阳的方向：从左前上方照过来，正面受光，右侧背光。 */
export const SUN = new Vector3(-0.62, 1.02, 0.5).normalize();

/** 地形、水、草木和天空。只画环境，不涉及规划的物件。 */
export class World {
  readonly group = new Group();
  readonly #greenery: Greenery;
  readonly #water: Water;
  readonly #sky: Sky;
  readonly #owned: { dispose(): void }[] = [];
  readonly #ground: Material;
  /** 只看低处时地面的切口。 */
  #cut: Mesh | null = null;

  /** `prop` 是草木和物件共用的材质，由外部持有。 */
  constructor(
    readonly terrain: Terrain,
    stage: Stage,
    light: Daylight,
    tiles: DataArrayTexture,
    prop: Material,
  ) {
    const survey = surveyTexture(terrain);
    const material = (this.#ground = terrainMaterial(stage, tiles, survey));
    this.#owned.push(material, survey);
    const marks = new SurveyMarks(terrain);
    this.#owned.push(marks);
    this.group.add(marks.group);
    for (const geometry of terrainGeometries(terrain)) {
      this.#owned.push(geometry);
      const mesh = new Mesh(geometry, material);
      mesh.castShadow = mesh.receiveShadow = true;
      this.group.add(mesh);
    }
    this.#greenery = new Greenery(terrain, prop);
    this.#water = new Water(terrain, stage, light, SUN);
    const { width, depth, sea } = terrain;
    this.#sky = new Sky(
      stage,
      light,
      SUN,
      new Vector3(width / 2, 0, depth / 2),
      Math.hypot(width, depth) / 2,
      sea,
    );
    this.group.add(this.#greenery.group, this.#water.group, this.#sky.group);
  }

  /** 示意用的草木和石头要不要显示。 */
  set green(shown: boolean) {
    this.#greenery.group.visible = shown;
  }
  /** 规划物件占了位置的草木不再显示。返回是否有变化。 */
  makeRoom(occupied: (x: number, y: number, z: number) => boolean): boolean {
    return this.#greenery.makeRoom(occupied);
  }
  /** 从这个高度切平，null 为不切。高出的部分由着色器隐去。 */
  cut(level: number | null): void {
    if (this.#cut) {
      this.group.remove(this.#cut);
      this.#cut.geometry.dispose();
      this.#cut = null;
    }
    const geometry = level === null ? null : cutGeometry(this.terrain, level);
    if (!geometry) return;
    this.#cut = new Mesh(geometry, this.#ground);
    this.#cut.receiveShadow = true;
    this.group.add(this.#cut);
  }
  update(time: number, near: number): void {
    this.#sky.update(time, near);
  }
  dispose(): void {
    this.cut(null);
    this.#greenery.dispose();
    this.#water.dispose();
    this.#sky.dispose();
    for (const o of this.#owned) o.dispose();
  }
}
