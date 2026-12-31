import {
  type BufferGeometry,
  type DataArrayTexture,
  type DataTexture,
  Group,
  type Material,
  Mesh,
  type PerspectiveCamera,
  Vector3,
} from "three";
import type { IconStore, Terrain } from "../../core";
import { Bubbles } from "./Bubbles";
import { Fixtures } from "./Fixtures";
import { GroundSkins } from "./groundSkins";
import { Greenery } from "./Greenery";
import { SunShade, castersOf, decorCasters, groundTexture } from "./groundMap";
import { Sky } from "./Sky";
import { Water } from "./Water";
import type { Daylight } from "./light";
import { type Stage, seaLook } from "./stage";
import { cutGeometry, terrainGeometries } from "./terrainGeometry";
import { SurveyMarks } from "./SurveyMarks";
import { terrainMaterial } from "./terrainMaterial";

/** 太阳的方向：从左前上方照过来，正面受光，右侧背光。 */
export const SUN = new Vector3(-0.62, 1.02, 0.5).normalize();
/** 一格在画面上不到这么多像素的地面，默认改用省事的画法。 */
export const LEAN_BELOW = 3.2;

/** 地形、水、草木和天空。只画环境，不涉及规划的物件。 */
export class World {
  readonly group = new Group();
  /** 一格小于这么多像素时用省事的画法，画质低时调大。 */
  leanBelow = LEAN_BELOW;
  readonly #stage: Stage;
  readonly #fixtures: Fixtures;
  readonly #greenery: Greenery;
  readonly #water: Water;
  readonly #sky: Sky;
  readonly #owned: { dispose(): void }[] = [];
  /** 近处的地面和远处的地面各用一种材质。 */
  readonly #ground: Material;
  readonly #far: Material;
  readonly #chunks: { readonly mesh: Mesh; readonly center: Vector3; readonly radius: number; lean: boolean }[] = [];
  readonly #skins: GroundSkins;
  /** 影子图，画质低、不用阴影贴图时才算。 */
  #shade: { readonly sun: SunShade; readonly map: DataTexture } | null = null;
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
    this.#stage = stage;
    const ground = groundTexture(terrain);
    stage.groundMap.value = ground;
    stage.sea.value = terrain.sea;
    stage.hazeFrom.value = Math.max(180, Math.hypot(terrain.width, terrain.depth) * 0.7);
    const look = seaLook(terrain);
    stage.seaFade.value.set(...look.fade);
    stage.seaKeep.value.set(...look.keep);
    stage.seaGlow.value = look.glow;
    stage.seaDusk.value.set(...look.dusk);
    stage.seaNet.value = look.net;
    // 直接引用，昼夜变化时跟着变。
    stage.veil.value = light.color[look.veil?.[0] ?? "haze"];
    stage.veilMost.value = look.veil?.[1] ?? 0;
    this.#skins = new GroundSkins(terrain);
    this.#ground = terrainMaterial(stage, tiles, this.#skins.uniforms, { lean: false });
    this.#far = terrainMaterial(stage, tiles, this.#skins.uniforms, { lean: true });
    this.#owned.push(this.#ground, this.#far, ground, this.#skins);
    const marks = new SurveyMarks(terrain);
    this.#owned.push(marks);
    this.group.add(marks.group);
    for (const geometry of terrainGeometries(terrain)) {
      this.#owned.push(geometry);
      const mesh = new Mesh(geometry, this.#ground);
      mesh.castShadow = mesh.receiveShadow = true;
      this.group.add(mesh);
      this.#chunks.push({ mesh, ...ball(geometry), lean: false });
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
    this.#fixtures = new Fixtures(terrain, prop);
    this.#owned.push(this.#fixtures);
    this.group.add(this.#greenery.group, this.#fixtures.group, this.#water.group, this.#sky.group);
    if (terrain.undersea) {
      const bubbles = new Bubbles(terrain, stage);
      this.#owned.push(bubbles);
      this.group.add(bubbles.mesh);
    }
  }

  /** 地面按素材包的图标贴图，null 为默认画法。 */
  dress(icons: IconStore | null, onReady: () => void): void {
    void this.#skins.use(icons, onReady);
  }

  /** 示意用的草木和石头要不要显示。 */
  set green(shown: boolean) {
    if (this.#greenery.group.visible === shown) return;
    this.#greenery.group.visible = shown;
    if (!this.#shade) return;
    this.#shade.sun.restamp(this.#casters());
    this.#shade.map.needsUpdate = true;
  }
  /** 规划物件占了位置的草木不再显示。返回是否有变化。 */
  makeRoom(occupied: (x: number, y: number, z: number) => boolean): boolean {
    return this.#greenery.makeRoom(occupied);
  }

  /** 影子图算好了没有。 */
  get baked(): boolean {
    return this.#shade !== null;
  }
  /** 岛上原有的东西里投影子的那些。 */
  #casters() {
    const { objects, decor } = this.terrain;
    return [...objects.flatMap(castersOf), ...(this.#greenery.group.visible ? decor.flatMap(decorCasters) : [])];
  }
  /**
   * 准备好影子图，供不用阴影贴图的画质使用。整座岛算一遍要一两百毫秒，所以用到时才算。
   * 刚算好时返回 true，规划里的物件要再用 `shadow` 补上。
   */
  bake(): boolean {
    if (this.#shade) return false;
    const sun = new SunShade(this.terrain, SUN, this.#casters());
    const map = sun.texture();
    this.#shade = { sun, map };
    this.#stage.shadeMap.value = map;
    this.#stage.sunToward.value.copy(sun.toward);
    this.#stage.sunAcross.value.copy(sun.across);
    return true;
  }
  /**
   * 规划里的物件变了：(x0, z0) 到 (x1, z1)（不含）这一片上，每列现在比地面高出 `heightAt` 格。
   * 影子图有变化时返回 true。还没有影子图时什么也不做。
   */
  shadow(x0: number, z0: number, x1: number, z1: number, heightAt: (x: number, z: number) => number): boolean {
    if (!this.#shade?.sun.recast(x0, z0, x1, z1, heightAt)) return false;
    this.#shade.map.needsUpdate = true;
    return true;
  }

  /** 从这个高度切平，null 为不切。高出的部分由着色器隐去。 */
  cut(level: number | null): void {
    if (this.#cut) {
      this.group.remove(this.#cut);
      this.#cut.geometry.dispose();
      this.#cut = null;
    }
    // 着色器里有 discard 时显卡没法提前跳过被挡住的像素，只在真的要切时才编译进去。
    for (const material of [this.#ground, this.#far]) {
      const { defines } = material;
      if (!defines || "CUT" in defines === (level !== null)) continue;
      if (level === null) delete defines.CUT;
      else defines.CUT = "";
      material.needsUpdate = true;
    }
    const geometry = level === null ? null : cutGeometry(this.terrain, level);
    if (!geometry) return;
    this.#cut = new Mesh(geometry, this.#ground);
    this.#cut.receiveShadow = true;
    this.group.add(this.#cut);
  }

  /** `pixels` 是画面的高度（实际画的像素数）。给了镜头，远处的地面就换成省事的画法。 */
  update(time: number, near: number, target: Vector3, camera?: PerspectiveCamera, pixels = 0): void {
    this.#sky.update(time, near);
    this.#fixtures.look(near > 0.2 ? target : null);
    if (!camera || pixels <= 0) return;
    // 一格在一格远处占多少像素。
    const scale = pixels / (2 * Math.tan((camera.fov * Math.PI) / 360));
    for (const chunk of this.#chunks) {
      const away = Math.max(1, camera.position.distanceTo(chunk.center) - chunk.radius);
      // 来回切换的界线错开一些，镜头微微一动不会跟着跳。
      const lean = scale / away < this.leanBelow * (chunk.lean ? 1.25 : 1);
      if (lean === chunk.lean) continue;
      chunk.lean = lean;
      chunk.mesh.material = lean ? this.#far : this.#ground;
    }
  }
  /** 现在有几块地面用的是省事的画法。 */
  get leanChunks(): number {
    return this.#chunks.filter((c) => c.lean).length;
  }

  dispose(): void {
    this.cut(null);
    this.#greenery.dispose();
    this.#water.dispose();
    this.#sky.dispose();
    this.#shade?.map.dispose();
    for (const o of this.#owned) o.dispose();
  }
}

function ball(geometry: BufferGeometry): { center: Vector3; radius: number } {
  if (!geometry.boundingSphere) geometry.computeBoundingSphere();
  const { center, radius } = geometry.boundingSphere!;
  return { center: center.clone(), radius };
}
