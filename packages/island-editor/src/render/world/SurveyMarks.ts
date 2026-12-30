import {
  ConeGeometry,
  Group,
  InstancedMesh,
  Matrix4,
  MeshBasicMaterial,
} from "three";
import { SURVEY, type Terrain } from "../../core";
import { splice } from "./stage";

/** 每多少格见方合成一个标记，免得成片的矛盾格插满标记。岛越大，合得越粗。 */
export const markBlock = (terrain: Terrain) =>
  Math.max(8, Math.ceil(Math.max(terrain.width, terrain.depth) / 24));

/** 标记立在哪些列上：每个 `markBlock` 见方的小块里有矛盾格就立一个，立在其中第一格。 */
export function markSpots(terrain: Terrain): { x: number; y: number; z: number }[] {
  const { survey, width, depth } = terrain;
  if (!survey) return [];
  const MARK_BLOCK = markBlock(terrain);
  const spots: { x: number; y: number; z: number }[] = [];
  for (let bz = 0; bz < depth; bz += MARK_BLOCK) {
    for (let bx = 0; bx < width; bx += MARK_BLOCK) {
      let first: { x: number; z: number } | null = null;
      let top = 0;
      for (let z = bz; z < Math.min(depth, bz + MARK_BLOCK); z++) {
        for (let x = bx; x < Math.min(width, bx + MARK_BLOCK); x++) {
          top = Math.max(top, terrain.standing(x, z));
          if (survey[z * width + x] === SURVEY.conflict) first ??= { x, z };
        }
      }
      if (first) spots.push({ x: first.x, y: top, z: first.z });
    }
  }
  return spots;
}

/** 与默认岛不同的地方，每个 `markBlock` 见方的小块取一处，供逐处去看。 */
export function changeSpots(terrain: Terrain): { x: number; z: number }[] {
  const size = markBlock(terrain);
  const blocks = new Map<string, { x: number; z: number }>();
  for (const at of terrain.changes) {
    const key = `${Math.floor(at.x / size)},${Math.floor(at.z / size)}`;
    if (!blocks.has(key)) blocks.set(key, at);
  }
  return [...blocks.values()];
}

/**
 * 矛盾格上立着的倒锥标记。离得越远画得越大，缩到全岛时仍然看得见；
 * 形状本身就是记号，不靠颜色辨认。
 */
export class SurveyMarks {
  readonly group = new Group();
  readonly #mesh: InstancedMesh | null = null;

  constructor(terrain: Terrain) {
    const spots = markSpots(terrain);
    if (spots.length === 0) return;
    // 四棱的倒锥，尖朝下指着那一格。
    const shape = new ConeGeometry(0.42, 1.3, 4).rotateX(Math.PI).translate(0, 0.95, 0);
    const material = new MeshBasicMaterial({ color: "#7a1436" });
    material.onBeforeCompile = (shader) => {
      shader.vertexShader = splice(shader.vertexShader, "begin_vertex", (c) => `${c}
        {
          vec3 root = (modelMatrix * instanceMatrix * vec4(0.0, 0.0, 0.0, 1.0)).xyz;
          transformed *= max(1.0, distance(cameraPosition, root) * 0.007);
        }`);
    };
    const mesh = new InstancedMesh(shape, material, spots.length);
    const m = new Matrix4();
    spots.forEach((s, i) => mesh.setMatrixAt(i, m.makeTranslation(s.x + 0.5, s.y, s.z + 0.5)));
    // 大小在着色器里随距离变，包围球不准，不做视锥剔除。
    mesh.frustumCulled = false;
    this.#mesh = mesh;
    this.group.add(mesh);
  }

  get count(): number {
    return this.#mesh?.count ?? 0;
  }
  dispose(): void {
    this.#mesh?.geometry.dispose();
    (this.#mesh?.material as MeshBasicMaterial | undefined)?.dispose();
  }
}
