import {
  BackSide,
  BufferGeometry,
  Group,
  IcosahedronGeometry,
  InstancedMesh,
  Matrix4,
  Mesh,
  MeshLambertMaterial,
  Quaternion,
  ShaderMaterial,
  SphereGeometry,
  Vector3,
} from "three";
import type { Daylight } from "./light";
import { INK_FRAGMENT, type Stage } from "./stage";

const CLOUDS = 11;

/** 天空、太阳的光晕，以及绕着岛缓慢飘的云。 */
export class Sky {
  readonly group = new Group();
  readonly #dome: Mesh<BufferGeometry, ShaderMaterial>;
  readonly #clouds: InstancedMesh<BufferGeometry, MeshLambertMaterial>;
  readonly #puffs: { angle: number; radius: number; height: number; offset: Vector3; size: Vector3; speed: number }[] =
    [];
  readonly #center: Vector3;

  constructor(stage: Stage, { color }: Daylight, sun: Vector3, center: Vector3, reach: number, sea: number) {
    this.#center = center;
    this.#dome = new Mesh(
      new SphereGeometry(3000, 32, 16),
      new ShaderMaterial({
        side: BackSide,
        depthWrite: false,
        depthTest: false,
        uniforms: {
          ...stage,
          zenith: { value: color.zenith },
          middle: { value: color.middle },
          disc: { value: color.disc },
          sun: { value: sun.clone().normalize() },
        },
        vertexShader: /* glsl */ `
          varying vec3 vDirection;
          void main() {
            vDirection = position;
            gl_Position = projectionMatrix * viewMatrix * vec4(position + cameraPosition, 1.0);
          }
        `,
        fragmentShader: /* glsl */ `
          varying vec3 vDirection;
          uniform vec3 haze;
          uniform vec3 zenith;
          uniform vec3 middle;
          uniform vec3 disc;
          uniform vec3 sun;
          ${INK_FRAGMENT}
          void main() {
            vec3 d = normalize(vDirection);
            vec3 c = mix(haze, middle, smoothstep(0.0, 0.22, d.y));
            c = mix(c, zenith, smoothstep(0.16, 0.85, d.y));
            float s = max(dot(d, sun), 0.0);
            c += disc * (pow(s, 12.0) * 0.16 + pow(s, 340.0) * 0.9);
            gl_FragColor = vec4(c, 1.0);
            #include <tonemapping_fragment>
            #include <colorspace_fragment>
            gl_FragColor = printed(gl_FragColor);
          }
        `,
      }),
    );
    this.#dome.renderOrder = -10;
    this.#dome.frustumCulled = false;

    // 云由几个压扁的圆球拼成，只待在岛的外围，不挡住建造的地方。
    const roll = (i: number, k: number) => {
      const v = Math.sin(i * 127.1 + k * 311.7) * 43758.5453;
      return v - Math.floor(v);
    };
    for (let i = 0; i < CLOUDS; i++) {
      const base = {
        angle: (i / CLOUDS) * Math.PI * 2 + roll(i, 1) * 0.5,
        radius: reach + 14 + roll(i, 2) * 70,
        height: sea + 9 + roll(i, 3) * 12,
        speed: 0.0016 + roll(i, 4) * 0.0014,
      };
      const width = 7 + roll(i, 5) * 9;
      const count = 5 + Math.floor(roll(i, 6) * 3);
      for (let k = 0; k < count; k++) {
        const t = k / (count - 1) - 0.5;
        const bulge = 1 - Math.abs(t) * 1.5;
        const size = width * (0.24 + 0.24 * bulge) * (0.8 + roll(i, k + 10) * 0.4);
        this.#puffs.push({
          ...base,
          offset: new Vector3(t * width * 1.5, bulge * width * 0.1, (roll(i, k + 20) - 0.5) * width * 0.5),
          size: new Vector3(size * 1.25, size * 0.62, size),
        });
      }
    }
    const material = new MeshLambertMaterial({ emissiveIntensity: 0.55, transparent: true, opacity: 0.94 });
    // 直接引用，昼夜变化时跟着变。从参数传进去会复制一份。
    material.color = color.cloud;
    material.emissive = color.cloudGlow;
    this.#clouds = new InstancedMesh(new IcosahedronGeometry(1, 3), material, this.#puffs.length);
    this.#clouds.frustumCulled = false;
    this.#clouds.renderOrder = 6;
    this.group.add(this.#dome, this.#clouds);
    this.update(0, 0);
  }

  /** `near` 为 1 时在地块里建造，云淡出，不干扰视线。 */
  update(time: number, near: number): void {
    const [at, turn, matrix] = [new Vector3(), new Quaternion(), new Matrix4()];
    this.#clouds.visible = near < 0.98;
    if (!this.#clouds.visible) return;
    this.#clouds.material.opacity = 0.94 * (1 - near);
    this.#puffs.forEach((p, i) => {
      const angle = p.angle + time * p.speed;
      turn.setFromAxisAngle(UP, -angle + Math.PI / 2);
      at.copy(p.offset).applyQuaternion(turn);
      at.x += this.#center.x + Math.cos(angle) * p.radius;
      at.z += this.#center.z + Math.sin(angle) * p.radius;
      at.y += p.height;
      this.#clouds.setMatrixAt(i, matrix.compose(at, turn, p.size));
    });
    this.#clouds.instanceMatrix.needsUpdate = true;
  }

  dispose(): void {
    for (const mesh of [this.#dome, this.#clouds]) {
      mesh.geometry.dispose();
      mesh.material.dispose();
    }
    this.#clouds.dispose();
  }
}

const UP = new Vector3(0, 1, 0);
