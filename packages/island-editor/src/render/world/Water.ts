import {
  BufferGeometry,
  DataTexture,
  Float32BufferAttribute,
  Group,
  LinearFilter,
  Mesh,
  RGFormat,
  ShaderMaterial,
  UnsignedByteType,
  Vector2,
  Vector3,
} from "three";
import type { Terrain } from "../../core";
import { SHORE_MARGIN, SHORE_REACH, shoreMap } from "./shoreMap";
import type { Daylight } from "./light";
import { INK_FRAGMENT, type Stage } from "./stage";

/** 水面比方块顶面低一点，岸边因此有一道台阶。 */
const WATER_DROP = 0.24;
const SEA_RADIUS = 2600;

/** 海、溪流、水潭和瀑布。 */
export class Water {
  readonly group = new Group();
  readonly #owned: { dispose(): void }[] = [];

  constructor(terrain: Terrain, stage: Stage, { color }: Daylight, sun: Vector3) {
    const map = shoreMap(terrain);
    const shores = new DataTexture(map.data, map.width, map.height, RGFormat, UnsignedByteType);
    shores.magFilter = shores.minFilter = LinearFilter;
    shores.unpackAlignment = 1;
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
        floorY: { value: terrain.floor },
        sea: { value: terrain.sea },
        sun: { value: sun.clone().normalize() },
        shallow: { value: color.shallow },
        middle: { value: color.water },
        deep: { value: color.deep },
        far: { value: color.far },
        spray: { value: color.foam },
        disc: { value: color.disc },
      },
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
    add(seaGeometry(terrain), 1);
    const inland = inlandGeometry(terrain);
    if (inland) add(inland, 2);
  }

  dispose(): void {
    for (const o of this.#owned) o.dispose();
  }
}

class Sheets {
  readonly position: number[] = [];
  /** 依次为水面高度、落水的程度、水花的程度。 */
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

function seaGeometry(terrain: Terrain): BufferGeometry {
  const s = new Sheets();
  const y = terrain.sea - WATER_DROP;
  const [cx, cz] = [terrain.width / 2, terrain.depth / 2];
  // 外圈切成扇形，远处的插值才不会失真。
  const ring = 48;
  const center = s.vertex(cx, y, cz, terrain.sea, 0, 0);
  const first = center + 1;
  for (const radius of [220, SEA_RADIUS]) {
    for (let i = 0; i < ring; i++) {
      const a = (i / ring) * Math.PI * 2;
      s.vertex(cx + Math.cos(a) * radius, y, cz + Math.sin(a) * radius, terrain.sea, 0, 0);
    }
  }
  for (let i = 0; i < ring; i++) {
    const j = (i + 1) % ring;
    s.index.push(center, first + j, first + i);
    s.quad(first + i, first + j, first + ring + j, first + ring + i);
  }
  return s.build();
}

/** 高于海面的水：每格一片水面，落差处加一道水帘。 */
function inlandGeometry(terrain: Terrain): BufferGeometry | null {
  const s = new Sheets();
  const out = 0.05;
  /** 相邻一格的水面有多高；没有水时按地面算。 */
  const levelAt = (x: number, z: number) => terrain.waterAt(x, z) || terrain.height(x, z);
  for (let z = 0; z < terrain.depth; z++) {
    for (let x = 0; x < terrain.width; x++) {
      const level = terrain.waterAt(x, z);
      if (level === 0 || level <= terrain.sea) continue;
      const y = level - WATER_DROP;
      // 上方有水落下来的那一侧翻起水花。
      const fed = (dx: number, dz: number) =>
        terrain.waterAt(x + dx, z + dz) > level ? 1 : 0;
      const [n, e, south, w] = [fed(0, -1), fed(1, 0), fed(0, 1), fed(-1, 0)];
      const v = (dx: number, dz: number, rush: number) =>
        s.vertex(x + dx, y, z + dz, level, 0, rush);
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
  attribute vec3 flow;
  varying vec3 vWorld;
  varying vec3 vFlow;
  void main() {
    vWorld = position;
    vFlow = flow;
    gl_Position = projectionMatrix * viewMatrix * vec4(position, 1.0);
  }
`;

const FRAGMENT = /* glsl */ `
  varying vec3 vWorld;
  varying vec3 vFlow;
  uniform float time;
  uniform vec4 plot;
  uniform float focus;
  uniform vec4 frame;
  uniform float frameOn;
  uniform vec3 line;
  uniform vec3 haze;
  uniform sampler2D shores;
  uniform vec2 extent;
  uniform float floorY;
  uniform float sea;
  uniform vec3 sun;
  uniform vec3 shallow;
  uniform vec3 middle;
  uniform vec3 deep;
  uniform vec3 far;
  uniform vec3 spray;
  uniform vec3 disc;
  ${INK_FRAGMENT}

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
  float toRect(vec2 at, vec4 rect) {
    vec2 center = (rect.xy + rect.zw) * 0.5;
    vec2 q = abs(at - center) - (rect.zw - rect.xy) * 0.5;
    return max(q.x, q.y);
  }

  void main() {
    vec2 at = vWorld.xz;
    vec3 toEye = cameraPosition - vWorld;
    float away = length(toEye);
    toEye /= away;
    float px = max(length(vec2(dFdx(at.x), dFdy(at.x))), length(vec2(dFdx(at.y), dFdy(at.y))));
    float near = 1.0 - smoothstep(0.12, 0.7, px);

    if (vFlow.y > 0.5) {
      // 水帘：竖直的水纹不断往下流。
      float along = abs(dFdx(at.x)) + abs(dFdy(at.x)) > abs(dFdx(at.y)) + abs(dFdy(at.y)) ? at.x : at.y;
      float streak = noise21(vec2(along * 5.0, vWorld.y * 0.7 + time * 3.2));
      streak = streak * 0.65 + noise21(vec2(along * 11.0, vWorld.y * 1.3 + time * 4.6)) * 0.35;
      vec3 c = mix(middle, spray * vec3(0.93, 0.99, 1.0), smoothstep(0.4, 0.72, streak) * 0.85);
      float foot = smoothstep(0.62, 1.0, vFlow.z + streak * 0.2);
      gl_FragColor = vec4(mix(c, spray, foot * 0.8), 0.93);
    } else {
      vec2 st = (at + ${SHORE_MARGIN.toFixed(1)}) / extent;
      vec2 map = texture2D(shores, clamp(st, 0.0, 1.0)).rg * 255.0;
      float ground = map.r + floorY;
      float shore = map.g / 255.0 * ${SHORE_REACH.toFixed(1)};
      float depth = max(0.0, vFlow.x - ground);
      vec2 past = max(abs(st - 0.5) - 0.5, 0.0) * extent;
      float open = length(past) + shore;

      vec3 c = mix(shallow, middle, smoothstep(0.1, 2.6, depth));
      c = mix(c, deep, smoothstep(2.5, 15.0, open));
      c = mix(c, far, smoothstep(40.0, 420.0, length(past)) * 0.55);
      // 深浅不一的水色块，与方块世界的格子对齐。
      float tone = hash21(floor(at / 2.0)) * 0.6 + noise21(at * 0.05 + time * 0.02) * 0.9;
      c *= 0.955 + 0.075 * tone;

      vec2 drift = vec2(time * 0.09, time * 0.06);
      float n1 = noise21(at * 0.62 + drift);
      float n2 = noise21(at * 0.74 - drift.yx + 7.0);
      float web = 1.0 - smoothstep(0.0, 0.075, abs(n1 - n2));
      c += web * vec3(0.10, 0.13, 0.12) * near * (1.0 - smoothstep(2.0, 5.0, depth) * 0.55);

      // 岸线上的白边，以及一圈圈推向岸边的浪。
      float wobble = noise21(at * 1.7 + time * 0.25) * 0.24;
      float foam = 1.0 - smoothstep(0.1, 0.24, shore - wobble * 0.7);
      float wave = fract(shore * 0.36 + time * 0.085 + noise21(at * 0.11) * 0.8);
      float crest = smoothstep(0.0, 0.05, wave) * (1.0 - smoothstep(0.05, 0.15, wave));
      crest *= (1.0 - smoothstep(1.2, 6.0, shore)) * smoothstep(0.42, 0.6, noise21(at * 0.42 + 3.0));
      float still = vFlow.x > floorY + 4.5 && shore < 4.0 && depth < 2.5 ? 0.35 : 1.0;
      foam = max(foam * 0.85, crest * 0.6 * still);
      foam = max(foam, smoothstep(0.35, 0.85, vFlow.z * (0.6 + noise21(at * 4.0 - time * 1.6) * 0.8)));
      c = mix(c, spray, clamp(foam, 0.0, 1.0));

      // 天光倒影和零星的闪光。
      float graze = pow(1.0 - max(toEye.y, 0.0), 4.0);
      c = mix(c, haze, graze * 0.62);
      vec3 ripple = normalize(vec3(n1 - 0.5, 3.4, n2 - 0.5));
      float glint = pow(max(dot(reflect(-sun, ripple), toEye), 0.0), 90.0);
      c += disc * glint * 0.5 * near;
      c = mix(c, haze, smoothstep(500.0, 2200.0, away));

      float outside = smoothstep(-0.02, 0.35, toRect(at, plot)) * focus;
      c = mix(c, mix(vec3(dot(c, vec3(0.3, 0.58, 0.12))), haze, 0.4), outside * 0.42);
      float w = max(0.07, px * 1.3);
      c = mix(c, line, (1.0 - smoothstep(w, w + px * 1.2, abs(toRect(at, plot)))) * 0.92 * focus);
      if (frameOn > 0.0) {
        float f = toRect(at, frame);
        float fw = max(0.16, px * 1.5);
        c = mix(c, line, frameOn * 0.2 * step(f, 0.0));
        c = mix(c, line, frameOn * (1.0 - smoothstep(fw, fw + px * 1.2, abs(f))));
      }
      float alpha = mix(0.62, 0.88, smoothstep(0.1, 2.4, depth));
      alpha = max(alpha, smoothstep(2.6, 3.7, depth));
      // 地面在最低处的地方没有画海底，离岸稍远就不能再透明。
      alpha = max(alpha, (1.0 - step(0.5, map.r)) * smoothstep(1.0, 9.0, shore));
      alpha = max(alpha, max(foam, smoothstep(0.0, 4.0, length(past))));
      gl_FragColor = vec4(c, alpha);
    }
    #include <tonemapping_fragment>
    #include <colorspace_fragment>
    // 岛名只印在海面上，岛上的溪流和瀑布不印。
    if (vFlow.y < 0.5 && vFlow.x < sea + 0.01) gl_FragColor = printed(gl_FragColor);
  }
`;
