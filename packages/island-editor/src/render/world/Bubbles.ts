import {
  Float32BufferAttribute,
  InstancedBufferAttribute,
  InstancedBufferGeometry,
  Mesh,
  ShaderMaterial,
} from "three";
import { SURVEY, type Terrain } from "../../core";
import { type Stage, WATER_DROP } from "./stage";

/** 每隔这么多格有一处冒泡的地方，位置在这一格里随机。 */
const PITCH = 12;
/** 一处同时有几个泡泡在往上走。 */
const STRING = 6;
/** 水浅于这么多格的地方不冒泡：泡泡刚出来就到水面了。 */
const SHALLOWEST = 2.5;

/** 0 到 1 之间的固定随机数：同样的输入总是同样的结果。 */
function roll(a: number, b: number, k: number): number {
  const v = Math.sin(a * 127.1 + b * 311.7 + k * 74.7) * 43758.5453;
  return v - Math.floor(v);
}

/** 冒泡的地方：在哪一格的水底，往上升多高到水面。 */
export interface Vent {
  readonly x: number;
  readonly y: number;
  readonly z: number;
  readonly rise: number;
}

/** 整座岛在海里时，水底哪些地方往上冒泡。位置是固定的，同一座岛每次都一样；平常的岛不冒。 */
export function bubbleVents(terrain: Terrain): Vent[] {
  if (!terrain.undersea) return [];
  const vents: Vent[] = [];
  for (let gz = 0; gz * PITCH < terrain.depth; gz++) {
    for (let gx = 0; gx * PITCH < terrain.width; gx++) {
      const x = Math.min(terrain.width - 1, Math.floor((gx + roll(gx, gz, 1)) * PITCH));
      const z = Math.min(terrain.depth - 1, Math.floor((gz + roll(gx, gz, 2)) * PITCH));
      if (terrain.surveyAt(x, z) === SURVEY.outside) continue;
      const bed = terrain.height(x, z);
      const rise = terrain.waterAt(x, z) - WATER_DROP - bed;
      if (rise >= SHALLOWEST) vents.push({ x: x + 0.5, y: bed, z: z + 0.5, rise });
    }
  }
  return vents;
}

/**
 * 从水底一串串往上冒的泡泡。每个泡泡是一张朝着镜头的小方片，位置在顶点着色器里按时间算，
 * 不占处理器；时间停住时（画质低、减少动态效果）泡泡停在半路。
 */
export class Bubbles {
  readonly mesh: Mesh<InstancedBufferGeometry, ShaderMaterial>;

  constructor(terrain: Terrain, stage: Stage) {
    const vents = bubbleVents(terrain);
    const geometry = new InstancedBufferGeometry();
    geometry.setAttribute("position", new Float32BufferAttribute([-1, -1, 0, 1, -1, 0, 1, 1, 0, -1, 1, 0], 3));
    geometry.setIndex([0, 1, 2, 0, 2, 3]);
    const vent = new Float32Array(vents.length * STRING * 4);
    const seed = new Float32Array(vents.length * STRING * 4);
    vents.forEach((v, i) => {
      // 同一处的泡泡差不多快，一个接一个错开。
      const speed = 1.1 + roll(i, 0, 3) * 0.8;
      for (let k = 0; k < STRING; k++) {
        const at = (i * STRING + k) * 4;
        vent.set([v.x, v.y, v.z, v.rise], at);
        seed.set(
          [(k + roll(i, k, 4) * 0.7) / STRING, speed * (0.9 + roll(i, k, 5) * 0.2), 0.15 + roll(i, k, 6) * 0.2, 0.4 + roll(i, k, 7)],
          at,
        );
      }
    });
    geometry.setAttribute("vent", new InstancedBufferAttribute(vent, 4));
    geometry.setAttribute("seed", new InstancedBufferAttribute(seed, 4));
    geometry.instanceCount = vents.length * STRING;
    const material = new ShaderMaterial({
      transparent: true,
      depthWrite: false,
      uniforms: { time: stage.time, night: stage.night, ceiling: stage.ceiling, plot: stage.plot, focus: stage.focus },
      vertexShader: VERTEX,
      fragmentShader: FRAGMENT,
    });
    this.mesh = new Mesh(geometry, material);
    // 泡泡散在整座岛上，方片自己的范围说明不了什么。
    this.mesh.frustumCulled = false;
    this.mesh.renderOrder = 3;
  }

  dispose(): void {
    this.mesh.geometry.dispose();
    this.mesh.material.dispose();
  }
}

const VERTEX = /* glsl */ `
  attribute vec4 vent;
  attribute vec4 seed;
  uniform float time;
  uniform vec4 plot;
  uniform float focus;
  varying vec2 vAt;
  varying float vHeight;
  varying float vFade;
  void main() {
    // 从水底升到水面，到头了从水底重新来。
    float t = fract(time * seed.y / vent.w + seed.x);
    vec3 at = vec3(vent.x, vent.y + t * vent.w, vent.z);
    // 越往上晃得越开。
    at.xz += vec2(sin(time * 1.7 + seed.x * 40.0 + t * 9.0), cos(time * 1.3 + seed.x * 23.0 + t * 7.0))
      * 0.13 * seed.w * (0.3 + t);
    vec4 seen = viewMatrix * vec4(at, 1.0);
    // 越往上水压越小，泡泡越大。
    seen.xy += position.xy * seed.z * (0.7 + 0.5 * t);
    vAt = position.xy;
    vHeight = at.y;
    // 刚冒出来时渐渐显出来，到水面破掉。地块以外的淡一些，免得抢眼。
    vec2 q = abs(vent.xz - (plot.xy + plot.zw) * 0.5) - (plot.zw - plot.xy) * 0.5;
    float beyond = max(q.x, q.y);
    vFade = smoothstep(0.0, 0.05, t) * (1.0 - smoothstep(0.92, 1.0, t))
      * (1.0 - 0.75 * smoothstep(1.0, 40.0, beyond) * focus);
    gl_Position = projectionMatrix * seen;
  }
`;

const FRAGMENT = /* glsl */ `
  uniform float ceiling;
  uniform float night;
  varying vec2 vAt;
  varying float vHeight;
  varying float vFade;
  void main() {
    float r = length(vAt);
    // 一个像素合多少个泡泡半径。离远了一个泡泡不到两三个像素，就淡掉，免得闪成一片噪点。
    float px = fwidth(r);
    if (r > 1.0 || vHeight > ceiling + 0.001) discard;
    // 一圈蓝边、里面几乎透明、左上一点高光：衬着浅色的沙地和深色的石头都看得出来。
    float rim = smoothstep(0.55, 0.86, r) * (1.0 - smoothstep(1.0 - px * 1.5, 1.0, r));
    float shine = 1.0 - smoothstep(0.0, 0.4, length(vAt - vec2(-0.36, 0.4)));
    float alpha = (0.2 + rim * 0.66 + shine * 0.75) * vFade * (1.0 - smoothstep(0.35, 0.9, px));
    vec3 tone = mix(vec3(0.9, 0.98, 1.0), vec3(0.17, 0.52, 0.86), rim);
    // 夜里跟着周围暗下来，不会一颗颗发亮。
    gl_FragColor = vec4(mix(tone, vec3(1.0), shine) * mix(1.0, 0.4, night), alpha);
    #include <tonemapping_fragment>
    #include <colorspace_fragment>
  }
`;
