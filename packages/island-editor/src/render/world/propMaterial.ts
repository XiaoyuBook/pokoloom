import {
  type Color,
  type DataArrayTexture,
  type Material,
  MeshLambertMaterial,
} from "three";
import { STAGE_FRAGMENT, STAGE_MAPS, STAGE_VERTEX, type Stage, WATER_DROP, onStage, splice } from "./stage";
import { TILE_CELLS, tileIndex } from "./tiles";

/** 放下时弹一下的时长，单位为秒。 */
export const POP_SECONDS = 0.3;

export interface PropTextures {
  readonly tiles: { value: DataArrayTexture };
  /** 从图标里取来的贴图，扩容时会换成新的对象。 */
  readonly skins: { value: DataArrayTexture };
}
/** 还没放下的预览：半透明，放不下时偏向 `tone`。 */
export interface Ghost {
  readonly tone: { value: Color };
  readonly blocked: { value: number };
}

/** 放下时从略小弹到原大。`born` 早于当前时刻时不动。 */
const POP = /* glsl */ `
  float t = clamp((clock - info.x) / ${POP_SECONDS.toFixed(2)}, 0.0, 1.0) - 1.0;
  transformed *= mix(0.55, 1.0, 1.0 + 2.9 * t * t * t + 1.9 * t * t);`;
const GHOST_UNIFORMS = /* glsl */ `
  uniform vec3 tone;
  uniform float blocked;`;
const GHOST = /* glsl */ `
  diffuseColor.rgb = mix(diffuseColor.rgb, tone, mix(0.12, 0.6, blocked));
  diffuseColor.a = mix(0.78, 0.62, blocked);`;
/**
 * 每个顶点查一次：脚下那一列的水面有多高，自己照不照得到太阳。
 * 影子只算地形投下来的，别的物件的不算，否则会被自己挡住。往脚下靠一点再查，正好在格子边上的顶点才不会查到隔壁去。
 */
const SURROUNDINGS_VERTEX = /* glsl */ `
  ${STAGE_MAPS}
  flat varying float vLevel;
  varying float vSun;
  void surroundings(vec2 foot, vec3 world) {
    vLevel = waterLevel(foot);
    vSun = sunlit(mix(world.xz, foot, 0.2), world.y, true);
  }`;
const SURROUNDINGS_FRAGMENT = /* glsl */ `
  flat varying float vLevel;
  varying float vSun;
  /** 泡在水里的部分蒙上水色。 */
  vec3 soaked(vec3 color) {
    // 先量好一个像素合多少格，再分支。
    float px = max(length(dFdx(vWorld.xz)), length(dFdy(vWorld.xz)));
    if (vLevel <= 0.0) return color;
    return underwater(color, vLevel - ${WATER_DROP.toFixed(2)} - vWorld.y, vWorld, 0.6, vSun, px);
  }`;

/**
 * 草木和物件共用的材质，只用于实例化绘制。顶点属性：
 * `color` 是颜色；`paint` 依次为随实例颜色变化的程度、摆动的程度、表面的编号、天黑以后发光的程度。
 * 编号的整数部分是细节纹理加一，小数部分是明显的程度；为负时，这个实例有图标贴图就用贴图。
 * `CARD` 表示立牌的正反面，`color` 的前两项是贴图坐标。
 * `paint` 的第一项为负时，改随实例的点缀色变化。
 * 每个实例的 `info` 是放下的时刻、贴图层号加一、点缀色（合成一个整数的 sRGB）。
 */
export function propMaterial(
  stage: Stage,
  textures: PropTextures,
  ghost?: Ghost,
): MeshLambertMaterial {
  const material = new MeshLambertMaterial({ transparent: ghost !== undefined });
  material.customProgramCacheKey = () => (ghost ? "prop-ghost" : "prop");
  return onStage(material, stage, { ...textures, ...ghost }, (shader) => {
    let v = splice(shader.vertexShader, "common", (c) => `${c}
      ${STAGE_VERTEX}
      attribute vec3 color;
      attribute vec4 paint;
      attribute vec3 info;
      varying vec3 vShade;
      varying float vLit;
      varying vec2 vCard;
      flat varying vec2 vSkin;
      flat varying float vTile;
      varying vec3 vLocal;
      varying vec3 vFaceLocal;
      varying vec2 vRoot;
      uniform float time;
      uniform float clock;
      uniform float breeze;
      ${SURROUNDINGS_VERTEX}`);
    v = splice(v, "color_vertex", () => /* glsl */ `
      {
        bool card = paint.z < ${(CARD + 0.5).toFixed(1)};
        vec3 dye = instanceColor;
        if (paint.x < 0.0) {
          vec3 s = vec3(floor(info.z / 65536.0), floor(mod(info.z, 65536.0) / 256.0), mod(info.z, 256.0)) / 255.0;
          dye = mix(pow((s + 0.055) / 1.055, vec3(2.4)), s / 12.92, vec3(lessThan(s, vec3(0.04045))));
        }
        vShade = (card ? vec3(1.0) : color) * mix(vec3(1.0), dye, abs(paint.x));
        vCard = color.xy;
        vLit = paint.w;
        // 第一项是层号加一，第二项表示直接按贴图坐标取色。
        vSkin = paint.z < 0.0 ? vec2(info.y, card ? 1.0 : 0.0) : vec2(0.0);
        vTile = card ? 0.0 : abs(paint.z);
      }`);
    v = splice(v, "begin_vertex", (c) => `${c}
      {
        mat3 turn = mat3(instanceMatrix);
        vec3 root = instanceMatrix[3].xyz;
        vRoot = root.xz;
        // 纹理坐标按占格对齐，相邻方块的花纹因此连成一片。
        vLocal = position + (root * turn) / max(1e-4, dot(turn[0], turn[0]));
        vFaceLocal = normal;
        float gust = sin(time * 1.3 + root.x * 0.35 + root.z * 0.22) + 0.5 * sin(time * 2.7 + root.x * 0.9);
        float lean = paint.y * breeze * gust * position.y * 0.028;
        transformed.x += lean;
        transformed.z += lean * 0.55;
        ${POP}
        vWorld = (instanceMatrix * vec4(transformed, 1.0)).xyz;
        vFace = normalize(turn * normal);
        surroundings(root.xz, vWorld);
      }`);
    shader.vertexShader = v;

    let f = splice(shader.fragmentShader, "common", (c) => `${c}
      ${STAGE_FRAGMENT}
      varying vec3 vShade;
      varying float vLit;
      varying vec2 vCard;
      flat varying vec2 vSkin;
      flat varying float vTile;
      varying vec3 vLocal;
      varying vec3 vFaceLocal;
      varying vec2 vRoot;
      uniform highp sampler2DArray tiles;
      uniform highp sampler2DArray skins;
      ${SURROUNDINGS_FRAGMENT}
      ${ghost ? GHOST_UNIFORMS : ""}`);
    // 实例颜色已经在顶点里乘过，这里不再乘一次。
    f = splice(f, "color_fragment", () => /* glsl */ `
      if (vWorld.y > ceiling + 0.001) discard;
      vec3 shade = vShade;
      vec3 side = normalize(vFaceLocal);
      vec3 size = abs(side);
      // 棱边两侧取的是贴图上不相连的两处，精度要按展开前的位置算，否则棱上会出现一圈虚线。
      vec3 dx = dFdx(vLocal);
      vec3 dy = dFdy(vLocal);
      bool top = size.y > 0.62;
      mat3 lay = top ? mat3(1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0)
        : size.x > size.z ? mat3(0.0, 0.0, 0.0, 0.0, -1.0, 0.0, side.x > 0.0 ? -1.0 : 1.0, 0.0, 0.0)
        : mat3(side.z > 0.0 ? 1.0 : -1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0);
      vec2 at = (lay * vLocal).xy;
      vec2 atX = (lay * dx).xy;
      vec2 atY = (lay * dy).xy;
      if (vSkin.x > 0.5) {
        float layer = vSkin.x - 1.0;
        shade *= vSkin.y > 0.5
          ? texture(skins, vec3(vCard, layer)).rgb
          : textureGrad(skins, vec3(at, layer + (top && side.y > 0.0 ? 1.0 : 0.0)), atX, atY).rgb;
      } else if (vTile > 0.5) {
        float tile = floor(vTile + 0.001) - 1.0;
        float grain = fract(vTile + 0.001) / 0.9;
        vec3 detail;
        if (abs(tile - ${tileIndex("leaf").toFixed(1)}) < 0.5) {
          // 叶团没有明显的棱面，三个方向混合。
          vec3 w = pow(size, vec3(4.0));
          w /= w.x + w.y + w.z;
          vec3 q = vLocal * 0.42;
          detail = texture(tiles, vec3(q.zy, tile)).rgb * w.x
            + texture(tiles, vec3(q.xz, tile)).rgb * w.y
            + texture(tiles, vec3(q.xy, tile)).rgb * w.z;
        } else {
          const float span = ${TILE_CELLS.toFixed(1)};
          detail = textureGrad(tiles, vec3(at / span, tile), atX / span, atY / span).rgb;
        }
        shade *= mix(vec3(1.0), detail * 2.0, grain);
      }
      diffuseColor.rgb = shade;
      ${ghost ? GHOST : ""}`);
    f = splice(f, "aomap_fragment", (c) => `${c}
      reflectedLight.directDiffuse *= cloudShade(vWorld.xz) * vSun;
      reflectedLight.directDiffuse += diffuseColor.rgb * lampLight();
      totalEmissiveRadiance += LAMP * (0.7 + 0.6 * diffuseColor.rgb) * vLit * night;`);
    f = splice(f, "opaque_fragment", (c) => `
      outgoingLight = stageLight(soaked(outgoingLight), vRoot, false, 0.0);
      ${c}`);
    shader.fragmentShader = f;
  });
}
/** 立牌正反面的编号，见 `propMaterial`。 */
export const CARD = -1000;

/** 素材包自带的材质也要随地块淡化、随工作层裁切，放下时一样弹一下。不改动原来的材质。 */
export function dressed(material: Material, stage: Stage, ghost?: Ghost): Material {
  const copy = material.clone();
  if (ghost) copy.transparent = true;
  copy.customProgramCacheKey = () => (ghost ? "dressed-ghost" : "dressed");
  return onStage(copy, stage, { ...ghost }, (shader) => {
    let v = splice(shader.vertexShader, "common", (c) => `${c}
      ${STAGE_VERTEX}
      attribute vec3 info;
      varying vec2 vRoot;
      uniform float clock;
      ${SURROUNDINGS_VERTEX}`);
    v = splice(v, "begin_vertex", (c) => `${c}
      {
        ${POP}
        vRoot = instanceMatrix[3].xz;
        vWorld = (instanceMatrix * vec4(transformed, 1.0)).xyz;
        vFace = vec3(0.0, 1.0, 0.0);
        surroundings(vRoot, vWorld);
      }`);
    shader.vertexShader = v;
    let f = splice(shader.fragmentShader, "common", (c) => `${c}
      ${STAGE_FRAGMENT}
      varying vec2 vRoot;
      ${SURROUNDINGS_FRAGMENT}
      ${ghost ? GHOST_UNIFORMS : ""}`);
    f = splice(f, "color_fragment", (c) => `${c}
      if (vWorld.y > ceiling + 0.001) discard;
      ${ghost ? GHOST : ""}`);
    // 素材包的材质各不相同，影子统一在最后压暗，不去动它自己的光照。
    f = splice(f, "opaque_fragment", (c) => `
      outgoingLight = stageLight(soaked(outgoingLight * mix(0.62, 1.0, vSun)), vRoot, false, 0.0);
      ${c}`);
    shader.fragmentShader = f;
  });
}
