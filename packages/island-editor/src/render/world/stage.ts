import { Color, type Material, type Texture, Vector3, Vector4 } from "three";
import { LAMPS } from "./lamps";
import { Daylight } from "./light";

/**
 * 地形、方块和草木共用的画面参数。同一份 uniform 传给所有材质，改一处全部生效。
 */
export function createStage(light = new Daylight()) {
  return {
    /** 水流、云和草木用的时间，不需要动的时候停住。 */
    time: { value: 0 },
    /** 一直往前走的时间，用于刚放下时的弹动。 */
    clock: { value: 0 },
    /** 当前地块：最小 x、最小 z、最大 x、最大 z。 */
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
  };
}
export type Stage = ReturnType<typeof createStage>;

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
  uniform float breeze;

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
    float outside = smoothstep(-0.02, 0.35, toRect(root, plot)) * focus;
    float grey = dot(color, vec3(0.3, 0.58, 0.12));
    color = mix(color, mix(vec3(grey), haze, 0.4), outside * 0.4);
    color = mix(color, haze, smoothstep(180.0, 760.0, distance(cameraPosition, vWorld)) * 0.4);
    if (marks < 0.5) return color;
    if (grid > 0.0 && flatTop && d < 0.0) {
      vec2 g = abs(fract(at - 0.5) - 0.5) / px;
      float l = 1.0 - smoothstep(0.4, 1.3, min(g.x, g.y));
      color = mix(color, line, l * 0.2 * grid * smoothstep(0.24, 0.07, px));
    }
    color = mix(color, line, outline(at, plot, max(0.07, px * 1.3), px) * 0.92 * focus);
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
