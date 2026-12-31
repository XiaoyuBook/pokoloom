import {
  BufferGeometry,
  DataTexture,
  Float32BufferAttribute,
  Group,
  LinearFilter,
  Mesh,
  RGBAFormat,
  ShaderMaterial,
  UnsignedByteType,
  Vector2,
  Vector3,
} from "three";
import type { Terrain } from "../../core";
import { DEPTH_STEP, SHORE_MARGIN, SHORE_REACH, shoreMap } from "./shoreMap";
import type { Daylight } from "./light";
import { INK_FRAGMENT, STAGE_FRAGMENT, STAGE_VERTEX, type Stage, WATER_DROP } from "./stage";

const SEA_RADIUS = 2600;

/**
 * 海、溪流、水潭和瀑布。
 * 水面本身只是薄薄一层：水色、水纹、岸边的白边和浪。水有多深、水底是什么样子，
 * 由水底的地面和水里的东西自己画（见 `underwater`），所以透过水看到的是一格格真实的水底。
 */
export class Water {
  readonly group = new Group();
  readonly #owned: { dispose(): void }[] = [];

  constructor(terrain: Terrain, stage: Stage, { color }: Daylight, sun: Vector3) {
    const map = shoreMap(terrain);
    const shores = new DataTexture(map.data, map.width, map.height, RGBAFormat, UnsignedByteType);
    shores.magFilter = shores.minFilter = LinearFilter;
    shores.needsUpdate = true;
    const material = new ShaderMaterial({
      transparent: true,
      depthWrite: false,
      uniforms: {
        ...stage,
        shores: { value: shores },
        extent: {
          value: new Vector2(terrain.width + SHORE_MARGIN * 2, terrain.depth + SHORE_MARGIN * 2),
        },
        sun: { value: sun.clone().normalize() },
        tint: { value: color.water },
        shallow: { value: color.shallow },
        spray: { value: color.foam },
        disc: { value: color.disc },
        // 整座岛在海里时，规划在水底进行：水面只留淡淡一层，格线和地块的框画在水底而不是水面上，
        // 正在规划的那块地上方再淡一些，免得水纹挡着看不清水底。
        clear: { value: terrain.undersea ? 1 : 0 },
        calm: { value: terrain.undersea ? 0.8 : 0 },
      },
      defines: dryBelowSea(terrain) ? { PITS: "" } : {},
      vertexShader: VERTEX,
      fragmentShader: FRAGMENT,
    });
    this.#owned.push(shores, material);
    const add = (geometry: BufferGeometry, order: number) => {
      this.#owned.push(geometry);
      const mesh = new Mesh(geometry, material);
      mesh.renderOrder = order;
      mesh.frustumCulled = false;
      this.group.add(mesh);
    };
    add(underGeometry(terrain), 0);
    add(seaGeometry(terrain), 1);
    const inland = inlandGeometry(terrain);
    if (inland) add(inland, 2);
  }

  dispose(): void {
    for (const o of this.#owned) o.dispose();
  }
}

/** 有没有比海面低、却不是海的地方：干的坑，或者更低的水潭。那里不能画海面。 */
export function dryBelowSea({ ground, water, sea }: Terrain): boolean {
  for (let i = 0; i < ground.length; i++) {
    if (ground[i]! < sea && water[i] !== sea) return true;
  }
  return false;
}

class Sheets {
  readonly position: number[] = [];
  /** 依次为水面高度、是什么面（-2 地图外垫在水下的底，-1 海面，0 别处的水面，1 往下落的水帘）、水花的程度。 */
  readonly flow: number[] = [];
  readonly index: number[] = [];

  vertex(x: number, y: number, z: number, level: number, fall: number, rush: number): number {
    this.position.push(x, y, z);
    this.flow.push(level, fall, rush);
    return this.position.length / 3 - 1;
  }
  quad(a: number, b: number, c: number, d: number): void {
    this.index.push(a, b, c, a, c, d);
  }
  build(): BufferGeometry {
    const g = new BufferGeometry();
    g.setAttribute("position", new Float32BufferAttribute(this.position, 3));
    g.setAttribute("flow", new Float32BufferAttribute(this.flow, 3));
    g.setIndex(this.index);
    return g;
  }
}

/** 地图四周多远以内垫着水底。 */
const UNDER_REACH = 260;

/**
 * 地图以外垫在水下的一大片底，颜色就是深水。地图里的水面是透明的，斜着看过去，
 * 视线会从地图边上穿出去：没有它就直接看到天了，地图四周一圈发白。
 */
export function underGeometry(terrain: Terrain): BufferGeometry {
  const s = new Sheets();
  // 比地图里最深的地方还低一点：地图外的海底最多垫到 12 层深，地图里的水可以比它深，垫高了会把深处盖住。
  const y = terrain.ground.reduce((low, g) => Math.min(low, g), terrain.floor) - 0.06;
  const [x0, z0, x1, z1] = [-UNDER_REACH, -UNDER_REACH, terrain.width + UNDER_REACH, terrain.depth + UNDER_REACH];
  const v = (x: number, z: number) => s.vertex(x, y, z, terrain.sea, -2, 0);
  s.quad(v(x0, z0), v(x0, z1), v(x1, z1), v(x1, z0));
  return s.build();
}

function seaGeometry(terrain: Terrain): BufferGeometry {
  const s = new Sheets();
  const y = terrain.sea - WATER_DROP;
  const [cx, cz] = [terrain.width / 2, terrain.depth / 2];
  // 外圈切成扇形，远处的插值才不会失真。
  const ring = 48;
  const center = s.vertex(cx, y, cz, terrain.sea, -1, 0);
  const first = center + 1;
  for (const radius of [220, SEA_RADIUS]) {
    for (let i = 0; i < ring; i++) {
      const a = (i / ring) * Math.PI * 2;
      s.vertex(cx + Math.cos(a) * radius, y, cz + Math.sin(a) * radius, terrain.sea, -1, 0);
    }
  }
  for (let i = 0; i < ring; i++) {
    const j = (i + 1) % ring;
    s.index.push(center, first + j, first + i);
    s.quad(first + i, first + j, first + ring + j, first + ring + i);
  }
  return s.build();
}

/** 不在海面上的水：每格一片水面，落差处加一道水帘。 */
export function inlandGeometry(terrain: Terrain): BufferGeometry | null {
  const s = new Sheets();
  const out = 0.05;
  const wet = (x: number, z: number) => {
    const level = terrain.waterAt(x, z);
    return level > terrain.height(x, z) ? level : 0;
  };
  /** 相邻一格的水面有多高；没有水时按地面算。 */
  const levelAt = (x: number, z: number) => wet(x, z) || terrain.height(x, z);
  for (let z = 0; z < terrain.depth; z++) {
    for (let x = 0; x < terrain.width; x++) {
      const level = wet(x, z);
      if (level === 0 || level === terrain.sea) continue;
      const y = level - WATER_DROP;
      // 上方有水落下来的那一侧翻起水花。
      const fed = (dx: number, dz: number) => (wet(x + dx, z + dz) > level ? 1 : 0);
      const [n, e, south, w] = [fed(0, -1), fed(1, 0), fed(0, 1), fed(-1, 0)];
      const v = (dx: number, dz: number, rush: number) => s.vertex(x + dx, y, z + dz, level, 0, rush);
      s.quad(
        v(0, 0, Math.max(n, w)),
        v(0, 1, Math.max(south, w)),
        v(1, 1, Math.max(south, e)),
        v(1, 0, Math.max(n, e)),
      );
      for (const [dx, dz] of [[0, 1], [1, 0], [0, -1], [-1, 0]] as const) {
        const next = levelAt(x + dx, z + dz);
        if (next >= level) continue;
        const [rx, rz] = [dz, -dx];
        const [ox, oz] = [x + 0.5 + dx * (0.5 + out) - rx / 2, z + 0.5 + dz * (0.5 + out) - rz / 2];
        const bottom = next - WATER_DROP;
        const edge = (u: number, h: number, rush: number) =>
          s.vertex(ox + rx * u, h, oz + rz * u, level, 1, rush);
        s.quad(edge(0, bottom, 1), edge(1, bottom, 1), edge(1, y, 0), edge(0, y, 0));
        // 从水面到水帘之间的唇边。
        const lip = (u: number, ahead: number) =>
          s.vertex(ox + rx * u - dx * out * (1 - ahead), y, oz + rz * u - dz * out * (1 - ahead), level, 0, 0.6);
        s.quad(lip(0, 1), lip(1, 1), lip(1, 0), lip(0, 0));
      }
    }
  }
  return s.index.length > 0 ? s.build() : null;
}

const VERTEX = /* glsl */ `
  ${STAGE_VERTEX}
  attribute vec3 flow;
  varying vec3 vFlow;
  void main() {
    vWorld = position;
    vFace = vec3(0.0, 1.0, 0.0);
    vFlow = flow;
    gl_Position = projectionMatrix * viewMatrix * vec4(position, 1.0);
  }
`;

const FRAGMENT = /* glsl */ `
  ${STAGE_FRAGMENT}
  varying vec3 vFlow;
  uniform sampler2D shores;
  uniform vec2 extent;
  uniform vec3 sun;
  uniform vec3 tint;
  uniform vec3 shallow;
  uniform vec3 spray;
  uniform vec3 disc;
  uniform float calm;
  uniform float clear;
  ${INK_FRAGMENT}

  /** 与别的材质一样变成屏幕上的颜色。水面与地图外的海底要先各自变好再叠，才与地图里叠出来的一样。 */
  vec3 shown(vec3 color) {
    #if defined( TONE_MAPPING )
      color = toneMapping(color);
    #endif
    return linearToOutputTexel(vec4(color, 1.0)).rgb;
  }

  void main() {
    vec2 at = vWorld.xz;
    vec3 toEye = cameraPosition - vWorld;
    float away = length(toEye);
    toEye /= away;
    // 一个像素合多少格。先取好，后面有分支。
    float px = max(length(vec2(dFdx(at.x), dFdy(at.x))), length(vec2(dFdx(at.y), dFdy(at.y))));
    bool alongX = abs(dFdx(at.x)) + abs(dFdy(at.x)) > abs(dFdx(at.y)) + abs(dFdy(at.y));
    float near = 1.0 - smoothstep(0.12, 0.7, px);

    if (vFlow.y < -1.5) {
      // 地图外垫在水下的底：和地图外的海面底下垫的颜色一样，两边接得上。
      gl_FragColor = vec4(shown(stageLight(seaDeep, at, true, 0.0)), 1.0);
      return;
    }
    if (vFlow.y > 0.5) {
      // 水帘：一道道水丝不断往下流，落到底溅起白沫。
      float along = alongX ? at.x : at.y;
      vec2 uv = vec2(along * 0.31, vWorld.y * 0.11 + time * 0.62);
      float streak = rippleAt(uv, 0.31, px).b * 0.65
        + rippleAt(uv * vec2(2.3, 1.7) + vec2(0.4, time * 0.31), 0.7, px).b * 0.35;
      vec3 c = mix(tint, spray * vec3(0.93, 0.99, 1.0), smoothstep(0.42, 0.7, streak) * 0.85);
      float foot = smoothstep(0.62, 1.0, vFlow.z + streak * 0.2);
      c = stageLight(mix(c, spray, foot * 0.8), at, false, 0.0);
      gl_FragColor = vec4(shown(c), 0.92);
      return;
    }

    vec2 st = (at + ${SHORE_MARGIN.toFixed(1)}) / extent;
    vec2 past = max(abs(st - 0.5) - 0.5, 0.0) * extent;
    vec2 land = extent - ${(SHORE_MARGIN * 2).toFixed(1)};
    bool mapped = at.x >= 0.0 && at.y >= 0.0 && at.x < land.x && at.y < land.y;
    #ifdef PITS
      // 比海面低却不是海的地方（干的坑、更低的水潭），海面不画。
      if (vFlow.y < -0.5 && mapped && abs(waterLevel(at) - vFlow.x) > 0.5) discard;
    #endif
    vec4 map = textureLod(shores, clamp(st, 0.0, 1.0), 0.0);
    float depth = map.r * ${(255 / DEPTH_STEP).toFixed(3)};
    float shore = map.g * ${SHORE_REACH.toFixed(1)} + length(past);
    vec2 flow = (map.ba - ${(128 / 255).toFixed(5)}) * ${(255 / 127).toFixed(5)};
    float moving = length(flow);

    // 水面只有淡淡一层颜色，浅处更淡。水底的深浅由水底自己画。
    vec3 c = mix(shallow, tint, smoothstep(0.2, 3.0, depth));
    float thin = mix(1.0, 0.35, clear);
    float alpha = mix(0.1, 0.24, smoothstep(0.2, 4.0, depth)) * thin;
    float foam = 1.0 - smoothstep(0.12, 0.3, shore);

    if (fine > 0.5) {
      vec2 drift = vec2(time * 0.019, time * 0.012);
      vec2 uv = at * 0.085 + drift;
      // 绿是缓慢的起伏，不透明度是一张疏网，拿来错开各处的节奏。
      vec4 swell = rippleAt(at * 0.031 - drift * 0.6, 0.031, px);
      float web;
      if (moving > 0.03) {
        // 流动的水：水纹顺着水流走。分两拍交替，免得越拉越长。
        float beat = fract(time * 0.4);
        vec2 carry = flow * 0.19;
        float a = rippleAt(uv - carry * beat, 0.085, px).r;
        float b = rippleAt(uv - carry * fract(beat + 0.5) + 0.37, 0.085, px).r;
        web = mix(a, b, abs(beat * 2.0 - 1.0));
      } else {
        web = rippleAt(uv + (swell.g - 0.5) * 0.1, 0.085, px).r;
      }
      float fineness = 0.035 + px * 0.12;
      float lines = (1.0 - smoothstep(fineness, fineness + 0.09, web)) * near;
      // 浅处的水纹亮一些，深水上只留淡淡的；流得快的地方更明显。
      float strength = (mix(0.5, 0.22, smoothstep(1.0, 6.0, depth)) + moving * 0.25) * mix(1.0, 0.6, clear);
      c += lines * strength * spray * vec3(0.82, 0.95, 0.9);
      alpha = max(alpha, lines * strength * 1.1);

      // 岸线上的白边跟着起伏进退，一圈圈的浪推向岸边。
      foam = 1.0 - smoothstep(0.12, 0.3, shore - (swell.g - 0.5) * 0.24);
      float wave = fract(shore * 0.36 + time * 0.085 + swell.a * 0.8);
      float crest = smoothstep(0.0, 0.05, wave) * (1.0 - smoothstep(0.05, 0.15, wave));
      crest *= (1.0 - smoothstep(1.2, 6.0, shore)) * smoothstep(0.42, 0.6, rippleAt(at * 0.07 + 0.3, 0.07, px).g);
      // 小水潭和溪流里没有一圈圈的浪。
      float still = vFlow.y > -0.5 ? 0.35 : 1.0;
      foam = max(foam * 0.85, crest * 0.6 * still);
      // 上面有水落下来的地方翻着白沫。
      foam = max(foam, smoothstep(0.35, 0.85, vFlow.z * (0.6 + swell.g * 0.8)));
      if (fine > 1.5) {
        // 零星的闪光。
        vec3 tilt = normalize(vec3(swell.g - 0.5, 3.4, swell.a - 0.5));
        float glint = pow(max(dot(reflect(-sun, tilt), toEye), 0.0), 90.0);
        c += disc * glint * 0.5 * near;
      }
    }
    foam = clamp(foam, 0.0, 1.0);
    c = mix(c, spray, foam);
    alpha = max(alpha, foam);

    // 斜着看过去，水面映着天光，看不到水底。
    float graze = pow(1.0 - max(toEye.y, 0.0), 4.0) * thin;
    c = mix(c, haze, graze * 0.62);
    alpha = max(alpha, graze * 0.85);
    c = mix(c, haze, smoothstep(hazeFrom * 2.6, hazeFrom * 11.0, away));
    c = stageLight(c, at, true, 1.0 - clear);
    alpha *= 1.0 - calm * (1.0 - smoothstep(-0.02, 0.35, toRect(at, plot))) * focus;

    if (mapped) {
      gl_FragColor = vec4(shown(c), alpha);
    } else {
      // 地图以外没有画水底：自己垫上深水的颜色。地图边上的水底也渐渐变成它，两边接得上。
      vec3 bed = stageLight(seaDeep, at, true, 0.0);
      gl_FragColor = vec4(mix(shown(bed), shown(c), alpha), 1.0);
    }
    // 岛名只印在海面上，岛上的溪流和水潭不印。
    if (vFlow.y < -0.5) gl_FragColor = printed(gl_FragColor);
  }
`;
