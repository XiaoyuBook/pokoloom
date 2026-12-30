import {
  Color,
  type DataArrayTexture,
  DataTexture,
  MeshLambertMaterial,
  NearestFilter,
  RedFormat,
  type Texture,
  UnsignedByteType,
} from "three";
import type { Terrain } from "../../core";
import { STAGE_FRAGMENT, STAGE_VERTEX, type Stage, onStage, splice } from "./stage";
import { TILE_CELLS, tileIndex } from "./tiles";

/** 每种材质的深浅两色，下标与 SURFACE 一致。成片的地面在两色之间缓慢过渡。 */
const TONES = [
  ["#b4d65c", "#dde67e"],
  ["#f1dfb6", "#fdf2d6"],
  ["#d3a26c", "#e6c08a"],
  ["#dcaa78", "#efcb9c"],
  ["#ebe0c8", "#faf4e4"],
] as const;

/**
 * 每列一个像素的勘测状态图。没有勘测数据的地形给一张 1×1 的“看清”。
 * 用完由调用方释放。
 */
export function surveyTexture(terrain: Terrain): DataTexture {
  const { survey, width, depth } = terrain;
  const texture = survey
    ? new DataTexture(new Uint8Array(survey), width, depth, RedFormat, UnsignedByteType)
    : new DataTexture(new Uint8Array(1), 1, 1, RedFormat, UnsignedByteType);
  texture.minFilter = texture.magFilter = NearestFilter;
  texture.unpackAlignment = 1;
  texture.needsUpdate = true;
  return texture;
}

/**
 * 勘测状态画在地面上的图案，不只靠颜色区分：未知是灰底斜条纹，矛盾是深色底上的叉，
 * 只有默认岛数据的是平常的地面上加圆点，改正过的每格有一圈深色方框。
 * 图案按世界坐标画，离得远时条纹自动变宽，缩到全岛也看得出哪一片是未知。
 */
export const SURVEY_FRAGMENT = /* glsl */ `
  uniform highp sampler2D survey;
  int surveyAt(vec2 column) {
    ivec2 size = textureSize(survey, 0);
    if (size.x <= 1 && size.y <= 1) return 0;
    ivec2 at = ivec2(floor(column));
    if (at.x < 0 || at.y < 0 || at.x >= size.x || at.y >= size.y) return 1;
    return int(texelFetch(survey, at, 0).r * 255.0 + 0.5);
  }
  vec3 surveyMark(vec3 color, vec2 column, vec2 at, bool flatTop) {
    int state = surveyAt(column);
    if (state == 0 || state == 5) return color;
    float px = max(max(length(dFdx(at)), length(dFdy(at))), 1e-4);
    if (state == 3) {
      if (!flatTop) return color;
      // 圆点的直径至少三个像素，离得远时变稀，不会糊成一片。
      float period = exp2(ceil(log2(max(1.0, px * 8.0))));
      float away = length(fract(at / period) - 0.5) * period;
      float mark = 1.0 - smoothstep(period * 0.17, period * 0.17 + px * 1.5, away);
      return mix(color, vec3(0.2, 0.23, 0.3), mark * 0.55);
    }
    if (state == 4) {
      vec3 ink = vec3(0.1, 0.16, 0.45);
      if (!flatTop) return color;
      vec2 e = min(fract(at), 1.0 - fract(at));
      float rim = min(e.x, e.y);
      float frame = smoothstep(0.08, 0.08 + px, rim) * (1.0 - smoothstep(0.2, 0.2 + px, rim));
      // 一格不足几个像素时框画不出来，整格换成深色。
      return mix(color, ink, mix(frame, 0.8, smoothstep(0.15, 0.3, px)));
    }
    if (state == 1) {
      vec3 paper = vec3(0.78, 0.8, 0.84);
      if (!flatTop) return paper * 0.9;
      // 条纹至少宽三个像素，周期取 1、2、4……格。
      float period = exp2(ceil(log2(max(1.0, px * 7.0))));
      float wave = abs(fract((at.x + at.y) / period) - 0.5) * 2.0;
      float w = 2.0 * px / period;
      float stripe = smoothstep(0.5 - w, 0.5 + w, wave);
      return mix(paper, vec3(0.5, 0.53, 0.6), stripe * 0.85);
    }
    vec3 warn = vec3(0.36, 0.1, 0.2);
    if (!flatTop) return warn;
    vec2 f = fract(at);
    float cross = min(abs(f.x - f.y), abs(f.x + f.y - 1.0));
    float inside = step(0.14, min(min(f.x, 1.0 - f.x), min(f.y, 1.0 - f.y)));
    float line = (1.0 - smoothstep(0.07, 0.07 + px * 1.5, cross)) * inside;
    // 一格不足四个像素时叉画不出来，整格用深色；远处另有立着的标记。
    return mix(warn, vec3(1.0, 0.93, 0.78), line * (1.0 - smoothstep(0.2, 0.3, px)));
  }
`;

export function terrainMaterial(
  stage: Stage,
  tiles: DataArrayTexture,
  survey: Texture,
): MeshLambertMaterial {
  const tones = { value: TONES.flat().map((c) => new Color(c)) };
  const tileOf = (["turf", "sand", "soil", "rock", "path"] as const).map(tileIndex);
  const uniforms = { tones, tiles: { value: tiles }, survey: { value: survey } };
  return onStage(new MeshLambertMaterial(), stage, uniforms, (shader) => {
    shader.vertexShader = splice(
      splice(shader.vertexShader, "common", (c) => `${c}
        ${STAGE_VERTEX}
        attribute vec4 cell;
        varying vec4 vCell;`),
      "begin_vertex",
      (c) => `${c}
        vWorld = position;
        vFace = normal;
        vCell = cell;`,
    );
    let f = shader.fragmentShader;
    f = splice(f, "common", (c) => `${c}
      ${STAGE_FRAGMENT}
      ${SURVEY_FRAGMENT}
      varying vec4 vCell;
      uniform vec3 tones[10];
      uniform highp sampler2DArray tiles;
      const float TILE_OF[5] = float[5](${tileOf.map((t) => t.toFixed(1)).join(", ")});
      vec3 tileAt(vec2 uv, int kind) {
        return texture(tiles, vec3(uv, TILE_OF[kind])).rgb * 2.0;
      }`);
    f = splice(f, "color_fragment", () => /* glsl */ `
      if (vWorld.y > ceiling + 0.001) discard;
      vec3 face = normalize(vFace);
      vec3 size = abs(face);
      bool flatTop = size.y > 0.62;
      vec2 at = flatTop ? vWorld.xz : vec2(size.x > size.z ? vWorld.z : vWorld.x, -vWorld.y);
      vec3 block = floor(vWorld - face * 0.5);
      float luck = hash21(block.xz + block.y * 17.0);
      int kind = int(vCell.x + 0.5);
      float below = vCell.y - vWorld.y;
      float shadeUnder = 0.0;
      if (!flatTop) {
        // 顶上一层的边缘垂下来，下面露出土层，再往下是岩石。
        float along = at.x;
        if (kind == 0) {
          float lip = 0.25 + 0.13 * abs(sin(along * 9.4248)) + 0.05 * sin(along * 4.1 + block.y);
          if (below > lip) {
            shadeUnder = 1.0 - smoothstep(0.0, 0.17, below - lip);
            kind = 2;
          }
        } else if (kind == 4 && below > 0.36) {
          shadeUnder = 1.0 - smoothstep(0.0, 0.12, below - 0.36);
          kind = 2;
        }
        float layer = vCell.y - block.y - 1.0;
        if (kind != 0 && kind != 4 && layer + luck * 0.9 > 1.5) kind = 3;
      }
      float drift = noise21(vWorld.xz * 0.075 + float(kind) * 13.0) * 0.72
        + noise21(vWorld.xz * 0.31 + 5.0) * 0.28;
      if (!flatTop) drift = 0.35 + 0.5 * hash21(vec2(block.y, float(kind)));
      float blend = smoothstep(0.24, 0.76, drift + (luck - 0.5) * 0.34);
      vec3 base = mix(tones[kind * 2], tones[kind * 2 + 1], blend);
      base *= tileAt(at / ${TILE_CELLS.toFixed(1)}, kind);

      // 每格边缘略微凹下，看得出是一块块方块。
      vec2 f = fract(at);
      vec2 px = max(fwidth(at), vec2(1e-4));
      float close = 1.0 - smoothstep(0.1, 0.34, max(px.x, px.y));
      vec2 toEdge = min(f, 1.0 - f);
      float groove = 1.0 - smoothstep(0.0, 0.055, min(toEdge.x, toEdge.y));
      base *= 1.0 - (kind == 4 ? 0.05 : 0.13) * groove * close;
      base *= 1.0 - 0.34 * shadeUnder;
      base *= 0.965 + 0.07 * luck;
      diffuseColor.rgb = surveyMark(base, block.xz + 0.5, vWorld.xz, flatTop);`);
    f = splice(f, "normal_fragment_begin", (c) => `${c}
      {
        vec2 bend = sign(f - 0.5) * smoothstep(vec2(0.36), vec2(0.5), abs(f - 0.5)) * 0.42 * close;
        vec3 right = flatTop ? vec3(1.0, 0.0, 0.0) : size.x > size.z ? vec3(0.0, 0.0, 1.0) : vec3(1.0, 0.0, 0.0);
        vec3 down = flatTop ? vec3(0.0, 0.0, 1.0) : vec3(0.0, -1.0, 0.0);
        normal = normalize((viewMatrix * vec4(normalize(face + right * bend.x + down * bend.y), 0.0)).xyz);
      }`);
    f = splice(f, "aomap_fragment", (c) => `${c}
      {
        float ao = vCell.z / 255.0;
        float open = vCell.w / 255.0;
        reflectedLight.indirectDiffuse *= ao * open;
        reflectedLight.directDiffuse *= mix(1.0, ao, 0.55) * mix(1.0, open, 0.5) * cloudShade(vWorld.xz);
        reflectedLight.directDiffuse += diffuseColor.rgb * ao * lampLight();
      }`);
    f = splice(f, "opaque_fragment", (c) => `
      outgoingLight = stageLight(outgoingLight, vWorld.xz, flatTop, 1.0);
      ${c}`);
    shader.fragmentShader = f;
  });
}
