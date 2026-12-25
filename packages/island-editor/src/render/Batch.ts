import {
  type BufferGeometry,
  type Color,
  InstancedBufferAttribute,
  InstancedMesh,
  type Material,
  type Matrix4,
  type Scene,
} from "three";

export interface MeshPart {
  readonly geometry: BufferGeometry;
  readonly material: Material;
}

/** 同一外观的全部实例。增删只动一个槽位，容量按倍数增长。 */
export class Batch {
  #meshes: InstancedMesh[];
  readonly #ids: number[] = [];
  readonly #slots = new Map<number, number>();

  constructor(
    readonly scene: Scene,
    parts: readonly MeshPart[],
    readonly configure: (mesh: InstancedMesh) => void,
  ) {
    this.#meshes = parts.map((p) => this.#create(p.geometry, p.material, 16));
  }

  add(id: number, matrix: Matrix4, color: Color): void {
    const slot = this.#ids.length;
    if (slot === this.#meshes[0]?.instanceMatrix.count) this.#grow(slot * 2);
    this.#ids.push(id);
    this.#slots.set(id, slot);
    for (const mesh of this.#meshes) {
      mesh.setMatrixAt(slot, matrix);
      mesh.setColorAt(slot, color);
      this.#touch(mesh);
    }
  }

  setColor(id: number, color: Color): void {
    const slot = this.#slots.get(id);
    if (slot === undefined) return;
    for (const mesh of this.#meshes) {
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
    for (const mesh of this.#meshes) {
      mesh.instanceMatrix.array.copyWithin(slot * 16, last * 16, last * 16 + 16);
      mesh.instanceColor!.array.copyWithin(slot * 3, last * 3, last * 3 + 3);
      this.#touch(mesh);
    }
  }

  clear(): void {
    this.#ids.length = 0;
    this.#slots.clear();
    for (const mesh of this.#meshes) mesh.count = 0;
  }

  /** 几何体和材质由外观缓存持有，这里只释放实例缓冲。 */
  dispose(): void {
    for (const mesh of this.#meshes) {
      this.scene.remove(mesh);
      mesh.dispose();
    }
    this.#meshes = [];
  }

  #touch(mesh: InstancedMesh): void {
    mesh.count = this.#ids.length;
    mesh.instanceMatrix.needsUpdate = true;
    mesh.instanceColor!.needsUpdate = true;
  }

  #create(geometry: BufferGeometry, material: Material | Material[], capacity: number) {
    const mesh = new InstancedMesh(geometry, material as Material, capacity);
    mesh.instanceColor = new InstancedBufferAttribute(new Float32Array(capacity * 3), 3);
    mesh.count = 0;
    mesh.frustumCulled = false;
    this.configure(mesh);
    this.scene.add(mesh);
    return mesh;
  }

  #grow(capacity: number): void {
    this.#meshes = this.#meshes.map((old) => {
      const mesh = this.#create(old.geometry, old.material, capacity);
      mesh.instanceMatrix.array.set(old.instanceMatrix.array);
      mesh.instanceColor!.array.set(old.instanceColor!.array);
      mesh.count = old.count;
      this.scene.remove(old);
      old.dispose();
      return mesh;
    });
  }
}
