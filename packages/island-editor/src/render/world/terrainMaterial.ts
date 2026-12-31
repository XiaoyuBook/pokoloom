import { Color, type DataArrayTexture, MeshLambertMaterial } from "three";
import { GROUND_SKIN_FRAGMENT, type GroundSkins } from "./groundSkins";
import { STAGE_FRAGMENT, STAGE_VERTEX, type Stage, WATER_DROP, onStage, splice } from "./stage";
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
 * 勘测状态画在地面上的图案，不只靠颜色区分：未知是灰底斜条纹，矛盾是深色底上的叉，
 * 只有默认岛数据的是平常的地面上加圆点，改正过的每格有一圈深色方框。
 * 图案按世界坐标画，离得远时条纹自动变宽，缩到全岛也看得出哪一片是未知。
 * `px` 是一个像素合多少格。
 */
export const SURVEY_FRAGMENT = /* glsl */ `
  vec3 surveyMark(vec3 color, int state, vec2 at, bool flatTop, float px) {
    if (state == 0 || state == 5) return color;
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

export interface TerrainLook {
  /**
   * 远处用的省事画法：一格只有几个像素，贴图、砖缝都看不出来，按平均色画。
   * 近处的一块块地面用完整的画法，两种材质各编译一次，切换时不用重新编译。
   * 大块的深浅两种画法算得一样，远近交界处看不出接缝。
   */
  readonly lean: boolean;
}

/**
 * 地面的材质。`defines` 里的 `CUT` 表示只看低处、切掉高处。
 * 影子查不查影子图、水底有没有光网，由舞台上的 `baked` 和 `fine` 决定，改它们不用重新编译。
 */
export function terrainMaterial(
  stage: Stage,
  tiles: DataArrayTexture,
  skins: GroundSkins["uniforms"],
  { lean }: TerrainLook,
): MeshLambertMaterial {
  const tones = { value: TONES.flat().map((c) => new Color(c)) };
  const tileOf = (["turf", "sand", "soil", "rock", "path"] as const).map(tileIndex);
  const uniforms = { tones, tiles: { value: tiles }, ...skins };
  const material = new MeshLambertMaterial();
  material.defines = lean ? { LEAN: "" } : {};
  return onStage(material, stage, uniforms, (shader) => {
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
      ${GROUND_SKIN_FRAGMENT}
      varying vec4 vCell;
      uniform vec3 tones[10];
      uniform highp sampler2DArray tiles;
      const float TILE_OF[5] = float[5](${tileOf.map((t) => t.toFixed(1)).join(", ")});
`);
    f = splice(f, "color_fragment", () => /* glsl */ `
      #ifdef CUT
        if (vWorld.y > ceiling + 0.001) discard;
      #endif
      vec3 face = normalize(vFace);
      vec3 size = abs(face);
      bool flatTop = size.y > 0.62;
      vec2 at = flatTop ? vWorld.xz : vec2(size.x > size.z ? vWorld.z : vWorld.x, -vWorld.y);
      vec3 block = floor(vWorld - face * 0.5);
      // 这一列在地面图里记着什么。
      ivec2 mapSize = textureSize(groundMap, 0);
      ivec2 column = ivec2(block.xz);
      bool mapped = column.x >= 0 && column.y >= 0 && column.x < mapSize.x && column.y < mapSize.y;
      vec4 own = texelFetch(groundMap, clamp(column, ivec2(0), mapSize - 1), 0) * 255.0;
      int both = int(own.r + 0.5);
      int state = mapped ? both & 7 : 5;
      int kind = min(both >> 3, 4);
      bool sliced = vCell.w < 128.0;
      // 墙面对着的是旁边那一列：水有多深、照不照得到太阳，都看那一列。
      vec2 openAt = flatTop ? vWorld.xz : vWorld.xz + face.xz * 0.5;
      float level = !mapped ? sea : flatTop ? own.g : waterLevel(openAt);
      float sunk = level != 0.0 ? level - ${WATER_DROP.toFixed(2)} - vWorld.y : -1.0;
      float luck = hash21(block.xz + block.y * 17.0);
      float below = vCell.y - vWorld.y;
      float shadeUnder = 0.0;
      if (sliced) kind = 3;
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
      float px = max(max(length(dFdx(vWorld.xz)), length(dFdy(vWorld.xz))), 1e-4);
      #ifndef LEAN
        vec2 tileUv = at / ${TILE_CELLS.toFixed(1)};
        vec2 tileDx = dFdx(tileUv), tileDy = dFdy(tileUv);
        vec2 atDx = dFdx(at), atDy = dFdy(at);
      #endif
      uint key = sliced ? 0u : groundKey(block, vCell.y, own.b);
      // 大块的深浅取自水纹图里缓慢起伏的那一层，比现算便宜。
      float swatch = rippleAt(vWorld.xz * 0.0137, 0.0137, px).g;
      #ifdef LEAN
        vec4 skin = groundTone(key, flatTop);
      #else
        vec4 skin = groundSkin(key, at, atDx, atDy, flatTop);
      #endif
      bool dressed = skin.a > 0.5;
      vec3 base;
      if (dressed) {
        base = skin.rgb;
        // 成片的地面有大块的深浅，不会一格一格重复。
        if (flatTop) base *= 0.9 + 0.2 * swatch;
        shadeUnder = 0.0;
        luck = 0.5;
      } else {
        float drift = flatTop
          ? swatch * 0.72 + rippleAt(vWorld.xz * 0.051 + 0.3, 0.051, px).g * 0.28 + (float(kind) * 0.37 - 0.6) * 0.2
          : 0.35 + 0.5 * hash21(vec2(block.y, float(kind)));
        float blend = smoothstep(0.24, 0.76, drift + (luck - 0.5) * 0.34);
        base = mix(tones[kind * 2], tones[kind * 2 + 1], blend);
        #ifndef LEAN
          base *= textureGrad(tiles, vec3(tileUv, TILE_OF[kind]), tileDx, tileDy).rgb * 2.0;
        #endif
      }
      #ifndef LEAN

        // 每格边缘略微凹下，看得出是一块块方块。有贴图的顶面连成一片，不画缝。
        float seam = dressed ? (flatTop ? 0.0 : 0.35) : 1.0;
        vec2 f = fract(at);
        float close = 1.0 - smoothstep(0.1, 0.34, px);
        vec2 toEdge = min(f, 1.0 - f);
        float groove = 1.0 - smoothstep(0.0, 0.055, min(toEdge.x, toEdge.y));
        base *= 1.0 - (kind == 4 ? 0.05 : 0.13) * groove * close * seam;
        // 台阶的上沿受光发亮，看起来是圆的。
        if (dressed && !flatTop) base *= 1.0 + 0.16 * (1.0 - smoothstep(0.03, 0.12, below)) * close;
      #endif
      base *= 1.0 - 0.34 * shadeUnder;
      base *= 0.965 + 0.07 * luck;
      vec3 marked = surveyMark(base, state, vWorld.xz, flatTop, px);
      // 贴图上的圆点只留淡淡一层：仍看得出没有核实过，又不盖住地面。水底下的不画。
      diffuseColor.rgb = state == 3 && (dressed || sunk > 0.0) ? mix(base, marked, sunk > 0.0 ? 0.0 : 0.22) : marked;`);
    f = splice(f, "normal_fragment_begin", (c) => `${c}
      #ifndef LEAN
      {
        vec2 bend = sign(f - 0.5) * smoothstep(vec2(0.36), vec2(0.5), abs(f - 0.5)) * 0.42 * close * seam;
        vec3 right = flatTop ? vec3(1.0, 0.0, 0.0) : size.x > size.z ? vec3(0.0, 0.0, 1.0) : vec3(1.0, 0.0, 0.0);
        vec3 down = flatTop ? vec3(0.0, 0.0, 1.0) : vec3(0.0, -1.0, 0.0);
        normal = normalize((viewMatrix * vec4(normalize(face + right * bend.x + down * bend.y), 0.0)).xyz);
      }
      #endif`);
    f = splice(f, "aomap_fragment", (c) => `${c}
      float sunny = 1.0;
      {
        float ao = vCell.z / 255.0;
        float open = own.a / 255.0;
        // 切口是剖开的里面，不算影子。
        if (!sliced) sunny = sunlit(openAt, vWorld.y, false);
        reflectedLight.indirectDiffuse *= ao * open;
        reflectedLight.directDiffuse *= mix(1.0, ao, 0.55) * mix(1.0, open, 0.5) * cloudShade(vWorld.xz) * sunny;
        reflectedLight.directDiffuse += diffuseColor.rgb * ao * lampLight();
      }`);
    f = splice(f, "opaque_fragment", (c) => `
      outgoingLight = underwater(outgoingLight, sunk, vWorld, flatTop ? 1.0 : 0.3, sunny, px);
      outgoingLight = stageLight(outgoingLight, vWorld.xz, flatTop, 1.0);
      ${c}`);
    shader.fragmentShader = f;
  });
}
