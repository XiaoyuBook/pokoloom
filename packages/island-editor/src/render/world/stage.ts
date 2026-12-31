import {
  Color,
  DataTexture,
  type Material,
  NearestFilter,
  RGBAFormat,
  type Texture,
  UnsignedByteType,
  Vector2,
  Vector3,
  Vector4,
} from "three";
import type { Terrain } from "../../core";
import { SOFT, packMargin } from "./groundMap";
import { LAMPS } from "./lamps";
import { Daylight } from "./light";
import { rippleTexture } from "./waterTextures";

/** 水面比方块顶面低一点，岸边因此有一道台阶。 */
export const WATER_DROP = 0.24;
type Triple = readonly [number, number, number];
/** 水怎么给水下的东西上色。着色器里的 `underwater` 照这几个数算，`throughWater` 是同一个算法。 */
export interface SeaLook {
  /** 每深一格，水的颜色盖上来多快：红、绿、蓝。红色最快。 */
  readonly fade: Triple;
  /** 再深也至少透出这么多原来的颜色。全是 0 时，深处只剩水色。 */
  readonly keep: Triple;
  /** 被盖掉的那部分，补回多少水自己的颜色。1 时深处是一片水色；小于 1 时只是变冷、变暗，花纹还在。 */
  readonly glow: number;
  /** 从多深起越往下越暗，每格暗多少。 */
  readonly dusk: readonly [number, number];
  /** 水底的光网一格合多少张图：1 是平常的浅滩，越小网眼越大。水深时网眼大，离远了也看得出来。 */
  readonly net: number;
  /**
   * 离正在规划的地块远了、离镜头远了的东西往什么颜色里隐，以及地块外最远处隐进去多少。
   * 颜色取自 `Daylight`，夜里跟着变暗。null 时用平常的雾色，地块外不隐。
   */
  readonly veil: readonly [color: "murk", most: number] | null;
}
/**
 * 平常的海。盖得比真水快得多：水是明显的青绿色，透出来的主要是水底一级一级的轮廓，而不是每块砖的花纹。
 */
export const OPEN_SEA: SeaLook = { fade: [1.2, 0.5, 0.5], keep: [0, 0, 0], glow: 1, dusk: [0, 0], net: 1, veil: null };
/**
 * 整座岛在海里时用的水：清得多。规划就在水底进行，隔着水也要认得出每一块是什么，
 * 所以只是偏冷、稍暗，原来的颜色至少留下一半；比城镇更深的地方才一路暗下去。
 */
export const CLEAR_SEA: SeaLook = {
  fade: [0.3, 0.1, 0.05],
  keep: [0.52, 0.8, 0.92],
  glow: 0.45,
  dusk: [0, 0.035],
  net: 0.5,
  // 在水下看不了太远：地块以外、镜头远处渐渐隐进水色里。
  veil: ["murk", 0.62],
};
/** 这片地形的水怎么上色。 */
export function seaLook(terrain: Pick<Terrain, "undersea" | "sea" | "origin">): SeaLook {
  if (!terrain.undersea) return OPEN_SEA;
  // 宝可梦中心门前那么深的地方是城镇所在，到那里为止不再变暗。
  const town = terrain.origin ? terrain.sea - terrain.origin.y : 0;
  return { ...CLEAR_SEA, dusk: [town + 3, CLEAR_SEA.dusk[1]] };
}
/** 在水面以下 depth 格的东西，红、绿、蓝各透出多少。 */
export function throughWater(depth: number, look: SeaLook): [number, number, number] {
  if (depth <= 0) return [1, 1, 1];
  const dusk = Math.exp(-Math.max(depth - look.dusk[0], 0) * look.dusk[1]);
  const through = (i: 0 | 1 | 2) => (look.keep[i] + (1 - look.keep[i]) * Math.exp(-depth * look.fade[i])) * dusk;
  return [through(0), through(1), through(2)];
}

/** 还没有地形时用的一个像素。 */
function onePixel(bytes: readonly number[]): DataTexture {
  const texture = new DataTexture(new Uint8Array(bytes), 1, 1, RGBAFormat, UnsignedByteType);
  texture.minFilter = texture.magFilter = NearestFilter;
  texture.needsUpdate = true;
  return texture;
}

/**
 * 地形、方块和草木共用的画面参数。同一份 uniform 传给所有材质，改一处全部生效。
 */
export function createStage(light = new Daylight()) {
  return {
    /** 水流、云和草木用的时间，不需要动的时候停住。 */
    time: { value: 0 },
    /** 一直往前走的时间，用于刚放下时的弹动。 */
    clock: { value: 0 },
    /** 镜头正看着的范围：最小 x、最小 z、最大 x、最大 z。建造时跟着镜头走，格线只画在里面，外面渐渐淡下去。 */
    plot: { value: new Vector4(0, 0, 0, 0) },
    /** 地块以外淡化的程度。 */
    focus: { value: 0 },
    /** 地块内格线的强度。 */
    grid: { value: 0 },
    /** 俯瞰时指针所在的地块框。 */
    frame: { value: new Vector4(0, 0, 0, 0) },
    frameOn: { value: 0 },
    /** 高于它的部分不画，用来看内部。 */
    ceiling: { value: 1e4 },
    line: { value: new Color("#ffffff") },
    haze: { value: light.color.haze },
    /** 0 是白天，1 是夜晚。夜里灯和窗户会亮。 */
    night: { value: 0 },
    /** 夜里照亮周围的灯，见 `lamps.ts`。 */
    lamps: { value: Array.from({ length: LAMPS }, () => new Vector4()) },
    lampCount: { value: 0 },
    /** 地块外和远处的东西往什么颜色里隐，以及地块外最远处隐进去多少。见 `SeaLook.veil`。 */
    veil: { value: light.color.haze },
    veilMost: { value: 0 },
    /** 离镜头多远开始蒙上远处的雾色。跟着岛的大小走：俯瞰整座岛时，岛本身不该发白。 */
    hazeFrom: { value: 180 },
    /** 云影与草木摆动的幅度，画质降低或减少动态效果时为 0。 */
    breeze: { value: 1 },
    /** 印在海面上的岛名，见 `Title.ts`。`inkBox` 是它在画面上的左、上、宽、高，单位为网页像素。 */
    inkMap: { value: null as Texture | null },
    inkBox: { value: new Vector4(0, 0, 1, 1) },
    inkOn: { value: 0 },
    /** 墨色，是最后显示出来的颜色，不再经过色调映射。 */
    ink: { value: light.ink },
    /** 画面的宽和高（像素），以及每个网页像素画几个像素。 */
    screen: { value: new Vector3(1, 1, 1) },
    /** 每列一个像素的地面图，见 `groundData`。换地形时换成新的。 */
    groundMap: { value: onePixel([0, 0, 0, 255]) as Texture },
    /** 每列一个像素的影子图，见 `SunShade`。 */
    shadeMap: { value: onePixel([packMargin(-4), 128, packMargin(-4), 0]) as Texture },
    /** 影子查影子图（1），还是用阴影贴图（0）。 */
    baked: { value: 0 },
    /** 朝太阳的水平方向（长度是每格影子降多少），和与它垂直的方向。 */
    sunToward: { value: new Vector2(1, 0) },
    sunAcross: { value: new Vector2(0, 1) },
    /** 可以无缝平铺的水纹，见 `rippleData`。 */
    ripple: { value: rippleTexture() as Texture },
    /** 地图以外的水面高度。 */
    sea: { value: 0 },
    /** 水下的东西要不要蒙上水色：画缩略图时为 0。 */
    wet: { value: 1 },
    /** 浅水和深水的颜色。地图以外的海就是深水的颜色。 */
    seaShallow: { value: light.color.shoal },
    seaDeep: { value: light.color.deep },
    /** 水怎么给水下的东西上色，见 `SeaLook`。换地形时跟着换。 */
    seaFade: { value: new Vector3(...OPEN_SEA.fade) },
    seaKeep: { value: new Vector3(...OPEN_SEA.keep) },
    seaGlow: { value: OPEN_SEA.glow },
    seaDusk: { value: new Vector2(...OPEN_SEA.dusk) },
    seaNet: { value: OPEN_SEA.net },
    /** 水的细致程度：0 只有水色和岸边的白边，1 加上水纹和浪，2 再加水底的光网和闪光。 */
    fine: { value: 2 },
  };
}
export type Stage = ReturnType<typeof createStage>;
/** 画面关掉时释放舞台自己的贴图。地面图和影子图归地形所有，不在这里释放。 */
export function disposeStage(stage: Stage): void {
  stage.ripple.value.dispose();
}

/** 顶点侧也要查地面图和影子图的材质用。 */
export const STAGE_MAPS = /* glsl */ `
  uniform highp sampler2D groundMap;
  uniform highp sampler2D shadeMap;
  uniform vec2 sunToward;
  uniform vec2 sunAcross;
  uniform float sea;
  uniform float baked;
  /** 这一列的水面高度，没有水为 0。地图以外是海。 */
  float waterLevel(vec2 at) {
    ivec2 size = textureSize(groundMap, 0);
    ivec2 column = ivec2(floor(at));
    if (column.x < 0 || column.y < 0 || column.x >= size.x || column.y >= size.y) return sea;
    return texelFetch(groundMap, column, 0).g * 255.0;
  }
  /**
   * (at, 高度 y) 处照不照得到太阳：0 在影子里，1 照得到。影子图记的是 at 所在那一列。
   * standing 为真时按立着的东西算，不被别的立着的东西挡。
   */
  float sunlit(vec2 at, float y, bool standing) {
    if (baked < 0.5) return 1.0;
    ivec2 size = textureSize(shadeMap, 0);
    ivec2 column = ivec2(floor(at));
    if (column.x < 0 || column.y < 0 || column.x >= size.x || column.y >= size.y) return 1.0;
    vec4 s = texelFetch(shadeMap, column, 0) * 255.0;
    vec2 off = at - vec2(column) - 0.5;
    float e = ((standing ? s.b : s.r) - 128.0) / 16.0;
    float margin = e * abs(e) + dot(off, sunToward);
    if (!standing) margin += (s.g - 128.0) / 15.875 * dot(off, sunAcross);
    return 1.0 - smoothstep(${(-SOFT[0]).toFixed(2)}, ${SOFT[1].toFixed(2)}, margin - (y - s.a));
  }
`;

export const STAGE_VERTEX = /* glsl */ `
  varying vec3 vWorld;
  varying vec3 vFace;
`;

/** 片元侧的公共部分：云影、地块淡化、格线与边框。 */
export const STAGE_FRAGMENT = /* glsl */ `
  varying vec3 vWorld;
  varying vec3 vFace;
  uniform float time;
  uniform vec4 plot;
  uniform float focus;
  uniform float grid;
  uniform vec4 frame;
  uniform float frameOn;
  uniform float ceiling;
  uniform vec3 line;
  uniform vec3 haze;
  uniform float night;
  uniform vec4 lamps[${LAMPS}];
  uniform int lampCount;
  uniform float hazeFrom;
  uniform float breeze;
  uniform sampler2D ripple;
  uniform float wet;
  uniform vec3 seaShallow;
  uniform vec3 seaDeep;
  uniform vec3 seaFade;
  uniform vec3 seaKeep;
  uniform float seaGlow;
  uniform vec2 seaDusk;
  uniform float seaNet;
  uniform vec3 veil;
  uniform float veilMost;
  uniform float fine;
  ${STAGE_MAPS}

  float hash21(vec2 p) {
    vec3 q = fract(vec3(p.xyx) * 0.1031);
    q += dot(q, q.yzx + 33.33);
    return fract((q.x + q.y) * q.z);
  }
  float noise21(vec2 p) {
    vec2 i = floor(p);
    vec2 f = fract(p);
    f = f * f * (3.0 - 2.0 * f);
    return mix(
      mix(hash21(i), hash21(i + vec2(1.0, 0.0)), f.x),
      mix(hash21(i + vec2(0.0, 1.0)), hash21(i + vec2(1.0, 1.0)), f.x),
      f.y
    );
  }
  /** 缓慢飘过的云影。 */
  float cloudShade(vec2 at) {
    if (breeze <= 0.0) return 1.0;
    vec2 p = at * 0.021 + vec2(time * 0.012, time * 0.005);
    float c = noise21(p) * 0.65 + noise21(p * 2.3 + 11.0) * 0.35;
    return 1.0 - 0.17 * smoothstep(0.52, 0.74, c) * breeze;
  }
  /** 灯火的颜色，线性空间。 */
  const vec3 LAMP = vec3(1.0, 0.6, 0.25);
  /** 夜里附近的灯照过来的光。背着灯的面也有一点，不会死黑。 */
  vec3 lampLight() {
    if (night < 0.01) return vec3(0.0);
    vec3 facing = normalize(vFace);
    float sum = 0.0;
    for (int i = 0; i < lampCount; i++) {
      vec3 to = lamps[i].xyz - vWorld;
      float away = max(length(to), 1e-3);
      float fade = max(0.0, 1.0 - away / lamps[i].w);
      sum += fade * fade * (0.35 + 0.65 * max(dot(facing, to / away), 0.0));
    }
    return LAMP * min(sum, 1.2) * 1.45 * night;
  }
  /** 取水纹。scale 是一格合多少张图，px 是一个像素合多少格：离得远就取模糊的一层，不闪。 */
  vec4 rippleAt(vec2 uv, float scale, float px) {
    return textureLod(ripple, uv, log2(max(px * scale * 128.0, 1.0)));
  }
  /**
   * 水下的东西：隔着水看是水的颜色，浅处青绿、越深越蓝，只有最浅的一两格还看得清水底本身；
   * 浅处有水面聚起来的光网在晃。
   * depth 是在水面以下多少格，upward 是朝上的程度，sunny 是照不照得到太阳，px 是一个像素合多少格。
   */
  vec3 underwater(vec3 color, float depth, vec3 world, float upward, float sunny, float px) {
    if (depth <= 0.0 || wet <= 0.0) return color;
    if (fine > 1.5 && px * seaNet < 0.6) {
      // 一张网被缓慢的起伏推着晃，看起来像水面聚下来的光。
      vec2 p = (world.xz * 0.23 + world.y * 0.07) * seaNet;
      float push = rippleAt(p * 0.31 + vec2(time * 0.021, -time * 0.017), 0.0713 * seaNet, px).g;
      float net = rippleAt(p + (push - 0.5) * 0.42 + vec2(time * 0.012, time * 0.009), 0.23 * seaNet, px).r;
      // 离得远时一格不到几个像素，网线淡出。
      float glow = (1.0 - smoothstep(0.03, 0.22, net)) * (1.0 - smoothstep(0.25, 0.6, px * seaNet));
      // 水越清，光网照得越深。
      color *= 1.0 + glow * 0.55 * upward * (0.25 + 0.75 * sunny) * exp(-depth * seaFade.b * 0.32) * min(1.0, depth * 2.5);
    }
    // 与 throughWater 是同一个算法。
    vec3 through = seaKeep + (1.0 - seaKeep) * exp(-depth * seaFade);
    through *= exp(-max(depth - seaDusk.x, 0.0) * seaDusk.y);
    vec3 water = mix(seaShallow, seaDeep, smoothstep(0.0, 9.0, depth * seaFade.g * 2.0));
    vec3 seen = color * through + water * (1.0 - through) * seaGlow;
    // 地图边上的水底渐渐隐进深水的颜色，与地图外面的海接得上。
    vec2 size = vec2(textureSize(groundMap, 0));
    float rim = min(min(world.x, world.z), min(size.x - world.x, size.y - world.z));
    seen = mix(seaDeep, seen, smoothstep(0.0, min(16.0, min(size.x, size.y) * 0.12), rim));
    return mix(color, seen, wet);
  }
  /** 点到矩形两组对边的距离，矩形内为负。 */
  vec2 toSides(vec2 at, vec4 rect) {
    return abs(at - (rect.xy + rect.zw) * 0.5) - (rect.zw - rect.xy) * 0.5;
  }
  float toRect(vec2 at, vec4 rect) {
    vec2 q = toSides(at, rect);
    return max(q.x, q.y);
  }
  /** 地面上的框线，w 是线宽的一半。崖壁正好落在框线上时不画，否则整面崖壁都是线的颜色。 */
  float outline(vec2 at, vec4 rect, float w, float px) {
    vec2 q = toSides(at, rect);
    vec2 facing = abs(vFace.xz);
    float flush = step(0.9, q.x > q.y ? facing.x : facing.y);
    return (1.0 - smoothstep(w, w + px * 1.2, abs(max(q.x, q.y)))) * (1.0 - flush);
  }
  /** root 决定算不算地块内，整株草木和整个物件因此不会被边界切成两半。 */
  vec3 stageLight(vec3 color, vec2 root, bool flatTop, float marks) {
    vec2 at = vWorld.xz;
    float px = max(length(vec2(dFdx(at.x), dFdy(at.x))), length(vec2(dFdx(at.y), dFdy(at.y))));
    px = max(px, 1e-4);
    float d = toRect(at, plot);
    float beyond = toRect(root, plot);
    // 这个范围跟着镜头走，边上慢慢淡下去，不画一道硬边。
    float outside = smoothstep(0.0, 24.0, beyond) * focus;
    float grey = dot(color, vec3(0.3, 0.58, 0.12));
    color = mix(color, mix(vec3(grey), veil, 0.4), outside * 0.4);
    // 在水下看不了太远：离地块越远，越隐进水色里。
    color = mix(color, veil, veilMost * smoothstep(1.0, 56.0, beyond) * focus);
    color = mix(color, veil, smoothstep(hazeFrom, hazeFrom * 4.2, distance(cameraPosition, vWorld)) * 0.4);
    if (marks < 0.5) return color;
    if (grid > 0.0 && flatTop && d < 0.0) {
      vec2 g = abs(fract(at - 0.5) - 0.5) / px;
      float l = 1.0 - smoothstep(0.4, 1.3, min(g.x, g.y));
      color = mix(color, line, l * 0.2 * grid * smoothstep(0.24, 0.07, px));
    }
    if (frameOn > 0.0) {
      color = mix(color, line, frameOn * 0.2 * step(toRect(at, frame), 0.0));
      color = mix(color, line, outline(at, frame, max(0.16, px * 1.5), px) * frameOn);
    }
    return color;
  }
`;

/** 海面和天空的片元着色器在最后调用 `printed`，把岛名按屏幕位置印上去。 */
export const INK_FRAGMENT = /* glsl */ `
  uniform sampler2D inkMap;
  uniform vec4 inkBox;
  uniform float inkOn;
  uniform vec3 ink;
  uniform vec3 screen;

  vec4 printed(vec4 color) {
    if (inkOn <= 0.0) return color;
    vec2 at = vec2(gl_FragCoord.x, screen.y - gl_FragCoord.y) / screen.z;
    at = (at - inkBox.xy) / inkBox.zw;
    if (at.x < 0.0 || at.y < 0.0 || at.x > 1.0 || at.y > 1.0) return color;
    float amount = texture2D(inkMap, vec2(at.x, 1.0 - at.y)).a * inkOn;
    // 底下的水光透出来一点，字像是印在水面上。
    float wet = dot(color.rgb, vec3(0.3, 0.58, 0.12));
    return vec4(mix(color.rgb, ink * (0.88 + wet * 0.24), amount * 0.96), max(color.a, amount));
  }
`;

/** 给 Three.js 自带的材质接上公共参数。`patch` 再做各自的改动。 */
export function onStage<T extends Material>(
  material: T,
  stage: Stage,
  uniforms: Record<string, { value: unknown }>,
  patch: (shader: { vertexShader: string; fragmentShader: string }) => void,
): T {
  material.onBeforeCompile = (shader) => {
    Object.assign(shader.uniforms, stage, uniforms);
    patch(shader);
  };
  return material;
}

/** 替换着色器里的一行 include。拼错名字时直接报错，不会悄悄失效。 */
export function splice(source: string, chunk: string, replace: (include: string) => string): string {
  const include = `#include <${chunk}>`;
  if (!source.includes(include)) throw new Error(`着色器里没有 ${chunk}`);
  return source.replace(include, () => replace(include));
}
