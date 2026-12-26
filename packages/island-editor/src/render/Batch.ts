import {
  BufferGeometry,
  type Color,
  InstancedBufferAttribute,
  InstancedMesh,
  type Material,
  type Matrix4,
  type Object3D,
} from "three";

export interface MeshPart {
  readonly geometry: BufferGeometry;
  readonly material: Material;
}
export interface Extra {
  /** 放下的时刻。 */
  readonly born: number;
  /** 图标贴图的层号加一，0 表示没有。 */
  readonly skin: number;
  /** 花果等点缀部分的颜色。 */
  readonly accent: Color;
}

/** 同一共享几何体当前被多少个活跃批次引用；仍有其他引用时不释放共享顶点/索引缓冲。 */
const SHARED_REFS = new WeakMap<BufferGeometry, number>();

interface Entry {
  readonly mesh: InstancedMesh;
  readonly shared: BufferGeometry;
}

/** 同一外观的全部实例。增删只动一个槽位，容量按倍数增长。 */
export class Batch {
  #entries: Entry[];
  readonly #ids: number[] = [];
  readonly #slots = new Map<number, number>();

  constructor(
    readonly parent: Object3D,
    parts: readonly MeshPart[],
    readonly configure: (mesh: InstancedMesh) => void,
  ) {
    this.#entries = parts.map((p) => this.#create(p.geometry, p.material, 16));
  }

  get size(): number {
    return this.#ids.length;
  }

  add(id: number, matrix: Matrix4, color: Color, extra?: Extra): void {
    const slot = this.#ids.length;
    if (slot === this.#entries[0]?.mesh.instanceMatrix.count) this.#grow(slot * 2);
    this.#ids.push(id);
    this.#slots.set(id, slot);
    for (const { mesh } of this.#entries) {
      mesh.setMatrixAt(slot, matrix);
      mesh.setColorAt(slot, color);
      if (extra) info(mesh).setXYZ(slot, extra.born, extra.skin, extra.accent.getHex());
      this.#touch(mesh);
    }
  }

  setColor(id: number, color: Color): void {
    const slot = this.#slots.get(id);
    if (slot === undefined) return;
    for (const { mesh } of this.#entries) {
      mesh.setColorAt(slot, color);
      mesh.instanceColor!.needsUpdate = true;
    }
  }

  remove(id: number): void {
    const slot = this.#slots.get(id);
    if (slot === undefined) return;
    // 用最后一个实例填补空位。
    const last = this.#ids.length - 1;
    const moved = this.#ids.pop()!;
    this.#slots.delete(id);
    if (slot !== last) {
      this.#ids[slot] = moved;
      this.#slots.set(moved, slot);
    }
    for (const { mesh } of this.#entries) {
      for (const { array, itemSize } of buffers(mesh)) {
        array.copyWithin(slot * itemSize, last * itemSize, (last + 1) * itemSize);
      }
      this.#touch(mesh);
    }
  }

  clear(): void {
    this.#ids.length = 0;
    this.#slots.clear();
    for (const { mesh } of this.#entries) mesh.count = 0;
  }

  /** 几何体和材质由外观缓存持有，这里只释放实例缓冲；最后一个引用离开时归还共享缓冲。 */
  dispose(): void {
    for (const entry of this.#entries) this.#drop(entry);
    this.#entries = [];
  }

  #touch(mesh: InstancedMesh): void {
    mesh.count = this.#ids.length;
    for (const buffer of buffers(mesh)) buffer.needsUpdate = true;
  }
  #drop({ mesh, shared }: Entry): void {
    this.parent.remove(mesh);
    const left = (SHARED_REFS.get(shared) ?? 1) - 1;
    if (left > 0) {
      SHARED_REFS.set(shared, left);
      const { geometry } = mesh;
      for (const name of Object.keys(geometry.attributes)) {
        if (name !== "info") geometry.deleteAttribute(name);
      }
      geometry.setIndex(null);
    } else {
      SHARED_REFS.delete(shared);
    }
    mesh.geometry.dispose();
    mesh.dispose();
  }

  #create(shared: BufferGeometry, material: Material | Material[], capacity: number): Entry {
    SHARED_REFS.set(shared, (SHARED_REFS.get(shared) ?? 0) + 1);
    // 顶点数据与其他批次共用，每个实例自己的数据另外存放。
    const geometry = new BufferGeometry();
    for (const [name, attribute] of Object.entries(shared.attributes)) {
      if (name !== "info") geometry.setAttribute(name, attribute);
    }
    geometry.setIndex(shared.index);
    geometry.setAttribute("info", new InstancedBufferAttribute(new Float32Array(capacity * 3), 3));
    const mesh = new InstancedMesh(geometry, material as Material, capacity);
    mesh.instanceColor = new InstancedBufferAttribute(new Float32Array(capacity * 3), 3);
    mesh.count = 0;
    mesh.frustumCulled = false;
    this.configure(mesh);
    this.parent.add(mesh);
    return { mesh, shared };
  }

  #grow(capacity: number): void {
    this.#entries = this.#entries.map((old) => {
      const next = this.#create(old.shared, old.mesh.material, capacity);
      const from = buffers(old.mesh);
      buffers(next.mesh).forEach((buffer, i) => buffer.array.set(from[i]!.array));
      next.mesh.count = old.mesh.count;
      this.#drop(old);
      return next;
    });
  }
}

const info = (mesh: InstancedMesh) =>
  mesh.geometry.getAttribute("info") as InstancedBufferAttribute;
const buffers = (mesh: InstancedMesh) => [mesh.instanceMatrix, mesh.instanceColor!, info(mesh)];
