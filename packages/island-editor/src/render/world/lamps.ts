import { type BufferGeometry, Vector3, Vector4 } from "three";
import type { Vec3 } from "../../core";

/** 同时照亮周围的灯最多这么多盏，再多时取离镜头最近的。 */
export const LAMPS = 24;

/** 一处灯火：前三项是位置，第四项是能照到多远。 */
export type Lamp = Vector4;

/** 形体里发亮的部分在哪里。没有灯火时为 null；窗玻璃只是透光，不算。 */
export function lampIn(geometry: BufferGeometry): Lamp | null {
  const paint = geometry.getAttribute("paint");
  const position = geometry.getAttribute("position");
  const [min, max] = [new Vector3(Infinity, Infinity, Infinity), new Vector3(-Infinity, -Infinity, -Infinity)];
  const at = new Vector3();
  for (let i = 0; i < position.count; i++) {
    if (paint.getW(i) < 0.99) continue;
    at.fromBufferAttribute(position, i);
    min.min(at);
    max.max(at);
  }
  if (min.x > max.x) return null;
  const size = max.clone().sub(min);
  const center = min.add(max).multiplyScalar(0.5);
  return lamp(center, Math.max(size.x, size.y, size.z));
}
/** 立牌上看不出哪里是灯，取偏上的地方。 */
export const lampAtop = ({ x, y, z }: Vec3): Lamp => lamp(new Vector3(0, y * 0.72, 0), Math.min(x, y, z) * 0.5);

/** 挂得高的灯照得远一些，不然照不到地面。 */
const lamp = ({ x, y, z }: Vector3, size: number): Lamp => new Vector4(x, y, z, 4.2 + Math.min(1.5, size) * 2 + Math.min(4, y));

/** 离 `eye` 最近的几盏写进 `slots`，返回写了几盏。 */
export function nearest(lamps: Iterable<Lamp>, eye: Vector3, slots: readonly Vector4[]): number {
  const far = (l: Lamp) => (l.x - eye.x) ** 2 + (l.y - eye.y) ** 2 + (l.z - eye.z) ** 2;
  const chosen = [...lamps].sort((a, b) => far(a) - far(b)).slice(0, slots.length);
  chosen.forEach((l, i) => slots[i]!.copy(l));
  return chosen.length;
}
