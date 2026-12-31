import * as fc from "fast-check";
import {
  type BufferGeometry,
  type InstancedMesh,
  Matrix4,
  MeshBasicMaterial,
  Ray,
  Vector3,
} from "three";
import { describe, expect, it } from "vitest";
import { type Decor, Plan, Terrain, demoIsland, vec } from "../src/core";
import { Greenery } from "../src/render/world/Greenery";
import { DEPTH_STEP, SHORE_MARGIN, SHORE_REACH, flowField, shoreMap } from "../src/render/world/shoreMap";
import { BEVEL, cutGeometry, terrainGeometries } from "../src/render/world/terrainGeometry";
import { landReach, paintPlan, paintTerrain } from "../src/ui/mapImage";
import { sampleCatalog, smallTerrain } from "./helpers";

interface Triangle {
  readonly points: readonly [Vector3, Vector3, Vector3];
  /** 按绕行方向算出的朝向。 */
  readonly facing: Vector3;
  /** 顶点上写着的法线。 */
  readonly normals: readonly Vector3[];
}
function triangles(geometries: readonly BufferGeometry[]): Triangle[] {
  return geometries.flatMap((g) => {
    const [position, normal, index] = [g.getAttribute("position"), g.getAttribute("normal"), g.index!];
    return Array.from({ length: index.count / 3 }, (_, i) => {
      const ids = [0, 1, 2].map((k) => index.getX(i * 3 + k));
      const points = ids.map((id) => new Vector3().fromBufferAttribute(position, id)) as [Vector3, Vector3, Vector3];
      const facing = points[1].clone().sub(points[0]).cross(points[2].clone().sub(points[0]));
      return { points, facing, normals: ids.map((id) => new Vector3().fromBufferAttribute(normal, id)) };
    });
  });
}
/** 沿射线看到的第一个正面朝外的位置。 */
function look(mesh: readonly Triangle[], from: Vector3, direction: Vector3): Vector3 | null {
  const ray = new Ray(from, direction);
  let best: Vector3 | null = null;
  for (const { points } of mesh) {
    const hit = ray.intersectTriangle(...points, true, new Vector3());
    if (hit && (!best || hit.distanceTo(from) < best.distanceTo(from))) best = hit;
  }
  return best;
}
const DOWN = new Vector3(0, -1, 0);

describe("地形的网格", () => {
  it("从上往下看，每一列的顶面都在地面高度；从四周看，外露的侧面都在", async () => {
    await fc.assert(
      fc.property(smallTerrain(6, 5), (terrain) => {
        const mesh = triangles(terrainGeometries(terrain));
        for (let z = 0; z < terrain.depth; z++) {
          for (let x = 0; x < terrain.width; x++) {
            const ground = terrain.height(x, z);
            const top = look(mesh, new Vector3(x + 0.5, 20, z + 0.5), DOWN);
            expect(top?.y).toBeCloseTo(ground, 5);
            for (const [dx, dz] of [[1, 0], [-1, 0], [0, 1], [0, -1]] as const) {
              for (let y = Math.max(terrain.height(x + dx, z + dz), 0); y < ground; y++) {
                // 从外露的那一格正中往里看，半格之外就是墙。
                const from = new Vector3(x + 0.5 + dx, y + 0.5, z + 0.5 + dz);
                const wall = look(mesh, from, new Vector3(-dx, 0, -dz));
                expect(wall?.distanceTo(from)).toBeCloseTo(0.5, 5);
              }
            }
          }
        }
      }),
      { numRuns: 60 },
    );
  });

  it("每个三角形都正面朝外，法线与它一致，不超出地形", async () => {
    await fc.assert(
      fc.property(smallTerrain(6, 5), (terrain) => {
        const reach = BEVEL + 0.01;
        for (const { points, facing, normals } of triangles(terrainGeometries(terrain))) {
          for (const n of normals) {
            expect(n.length()).toBeGreaterThan(0.7);
            // 圆角面上法线与平面朝向最多差一个直角。
            if (facing.length() > 1e-7) expect(n.dot(facing) / facing.length()).toBeGreaterThan(-0.02);
          }
          for (const p of points) {
            expect(p.x).toBeGreaterThanOrEqual(-reach);
            expect(p.z).toBeGreaterThanOrEqual(-reach);
            expect(p.x).toBeLessThanOrEqual(terrain.width + reach);
            expect(p.z).toBeLessThanOrEqual(terrain.depth + reach);
            expect(p.y).toBeLessThanOrEqual(terrain.peak + 1e-5);
          }
        }
      }),
      { numRuns: 60 },
    );
  });

  it("切平时，切口正好盖住比它高的列", async () => {
    await fc.assert(
      fc.property(smallTerrain(6, 5), fc.integer({ min: 0, max: 6 }), (terrain, level) => {
        const geometry = cutGeometry(terrain, level);
        const mesh = geometry ? triangles([geometry]) : [];
        let taller = 0;
        for (let z = 0; z < terrain.depth; z++) {
          for (let x = 0; x < terrain.width; x++) {
            const cut = terrain.height(x, z) > level;
            if (cut) taller++;
            const seen = look(mesh, new Vector3(x + 0.5, 20, z + 0.47), DOWN);
            if (cut) expect(seen?.y).toBeCloseTo(level, 6);
            else expect(seen).toBeNull();
          }
        }
        expect(geometry === null).toBe(taller === 0);
        const area = mesh.reduce((sum, t) => sum + t.facing.length() / 2, 0);
        expect(area).toBeCloseTo(taller, 4);
      }),
    );
  });

  it("整座岛的三角形数量在预算内", () => {
    const count = terrainGeometries(demoIsland()).reduce((n, g) => n + g.index!.count / 3, 0);
    expect(count).toBeLessThan(260_000);
  });
});

describe("水面的岸线", () => {
  it("记下的是水有多深和离最近陆地的距离", async () => {
    await fc.assert(
      fc.property(smallTerrain(5, 4), (terrain) => {
        const { width, height, scale, data } = shoreMap(terrain);
        expect([width, height]).toEqual([
          (terrain.width + SHORE_MARGIN * 2) * scale,
          (terrain.depth + SHORE_MARGIN * 2) * scale,
        ]);
        const dry: [number, number][] = [];
        for (let y = 0; y < terrain.depth * scale; y++) {
          for (let x = 0; x < terrain.width * scale; x++) {
            const wet = terrain.waterAt(Math.floor(x / scale), Math.floor(y / scale)) > 0;
            if (!wet) dry.push([x + SHORE_MARGIN * scale, y + SHORE_MARGIN * scale]);
          }
        }
        // 四角、中心和一条斜线上各取几点。
        for (let i = 0; i < 40; i++) {
          const [x, y] = [(i * 37) % width, (i * 53) % height];
          const at = (y * width + x) * 4;
          const cell = [Math.floor(x / scale) - SHORE_MARGIN, Math.floor(y / scale) - SHORE_MARGIN] as const;
          // 地图以外是海；没有水的地方深度为 0。
          const level = terrain.inside(...cell) ? terrain.waterAt(...cell) : terrain.sea;
          const deep = Math.max(0, level - terrain.height(...cell));
          expect(data[at]).toBe(Math.min(255, deep * DEPTH_STEP));
          const away = Math.min(...dry.map(([dx, dy]) => Math.hypot(dx - x, dy - y)));
          const cells = Math.min(SHORE_REACH, Math.max(0, away - 0.5) / scale);
          expect(data[at + 1]).toBe(Math.round((cells / SHORE_REACH) * 255));
        }
      }),
      { numRuns: 25 },
    );
  });
});

describe("水往哪边流", () => {
  /** 一行地形：`levels` 是每列的水面高度，0 为陆地（高 9）。水底都在 1。 */
  const strip = (levels: readonly number[], sea = 2) =>
    new Terrain({
      name: "测试",
      width: levels.length,
      depth: 1,
      ground: Uint8Array.from(levels, (l) => (l === 0 ? 9 : 1)),
      water: Uint8Array.from(levels),
      surface: new Uint8Array(levels.length),
      sea,
      floor: 0,
      places: [],
      decor: [],
    });
  const eastward = (terrain: Terrain) => Array.from({ length: terrain.width }, (_, x) => flowField(terrain)[x * 2]!);

  it("高处的水朝落差流，越靠近落差越快；海和没有出口的水潭不动", () => {
    // 两头是陆地，中间一段高 6 的溪水往东落进高 4 的水潭。
    const flow = eastward(strip([0, 6, 6, 6, 6, 4, 4, 0]));
    expect(flow[4]).toBe(1);
    for (const x of [1, 2, 3]) {
      expect(flow[x]).toBeGreaterThan(0);
      expect(flow[x]).toBeLessThan(flow[x + 1]!);
    }
    // 底下的水潭四周都比它高，没有地方流。
    expect([flow[0], flow[5], flow[6], flow[7]]).toEqual([0, 0, 0, 0]);
    // 海面不流动，哪怕旁边有更低的地方。
    expect(eastward(strip([2, 2, 2, 2])).every((v) => v === 0)).toBe(true);
    // 往西流的是负的；流进地图外面的海也算落差。
    const west = eastward(strip([5, 5, 5, 0]));
    expect(west[0]).toBe(-1);
    expect(west[2]).toBeLessThan(0);
    expect(west[2]).toBeGreaterThan(west[0]!);
  });

  it("每一处的流速都不超过 1，写进岸线图时不会溢出", async () => {
    await fc.assert(
      fc.property(smallTerrain(6, 5), (terrain) => {
        const flow = flowField(terrain);
        for (let i = 0; i < terrain.width * terrain.depth; i++) {
          const speed = Math.hypot(flow[i * 2]!, flow[i * 2 + 1]!);
          expect(speed).toBeLessThanOrEqual(1 + 1e-6);
          const wet = terrain.water[i]! > terrain.ground[i]!;
          // 陆地和海面上没有流动。
          if (!wet || terrain.water[i] === terrain.sea) expect(speed).toBe(0);
        }
        const { data } = shoreMap(terrain);
        for (let i = 2; i < data.length; i += 4) {
          expect(data[i]).toBeGreaterThanOrEqual(1);
          expect(data[i + 1]).toBeGreaterThanOrEqual(1);
        }
      }),
      { numRuns: 40 },
    );
  });
});

describe("岛上的草木", () => {
  const decor = (kind: Decor["kind"], x: number, z: number): Decor => ({
    kind,
    at: vec(x + 0.5, 2, z + 0.5),
    scale: 1,
    turn: 0,
    variant: 0.3,
  });
  const terrain = new Terrain({
    name: "测试",
    width: 12,
    depth: 12,
    ground: new Uint8Array(144).fill(2),
    water: new Uint8Array(144),
    surface: new Uint8Array(144),
    sea: 1,
    floor: 0,
    places: [],
    decor: [decor("tree", 3, 3), decor("bush", 9, 9), decor("flower", 6, 2)],
  });
  /** 画面上还看得见的草木在哪些列。 */
  const shown = (greenery: Greenery) =>
    greenery.group.children
      .flatMap((mesh) => {
        const instanced = mesh as InstancedMesh;
        return Array.from({ length: instanced.count }, (_, i) => {
          const m = new Matrix4();
          instanced.getMatrixAt(i, m);
          return m.determinant() === 0 ? [] : [`${Math.floor(m.elements[12]!)},${Math.floor(m.elements[14]!)}`];
        }).flat();
      })
      .sort();

  it("物件占了位置就让开，移走后恢复", () => {
    const greenery = new Greenery(terrain, new MeshBasicMaterial());
    expect(shown(greenery)).toEqual(["3,3", "6,2", "9,9"]);
    expect(greenery.makeRoom((x, y, z) => x === 9 && y === 2 && z === 9)).toBe(true);
    expect(shown(greenery)).toEqual(["3,3", "6,2"]);
    expect(greenery.makeRoom((x, y, z) => x === 9 && y === 2 && z === 9)).toBe(false);
    // 树冠所在的高度也算。
    expect(greenery.makeRoom((x, y, z) => x === 3 && y === 4 && z === 3)).toBe(true);
    expect(shown(greenery)).toEqual(["6,2", "9,9"]);
    expect(greenery.makeRoom(() => false)).toBe(true);
    expect(shown(greenery)).toEqual(["3,3", "6,2", "9,9"]);
    greenery.dispose();
  });
});

describe("小地图", () => {
  it("规划了物件的列标上颜色，其余不变", async () => {
    const island = demoIsland();
    const base = paintTerrain(island);
    const at = fc.record({ x: fc.integer({ min: 0, max: 158 }), z: fc.integer({ min: 0, max: 158 }) });
    await fc.assert(
      fc.property(fc.array(at, { maxLength: 10 }), fc.constantFrom("blk_brick", "furn_table_2x1x2"), (spots, id) => {
        const plan = Plan.island(sampleCatalog);
        for (const { x, z } of spots) {
          plan.commit([], [{ placeableId: id, at: vec(x, 40, z), rotation: 0 }]);
        }
        const painted = paintPlan(base, plan);
        const columns = new Set<number>();
        for (const piece of plan.pieces.values()) {
          const { min, size } = plan.boxOf(piece);
          for (let z = min.z; z < min.z + size.z; z++) {
            for (let x = min.x; x < min.x + size.x; x++) columns.add(z * 160 + x);
          }
        }
        const changed = new Set<number>();
        painted.forEach((v, i) => {
          if (v !== base.data[i]) changed.add(i >> 2);
        });
        expect([...changed].sort()).toEqual([...columns].sort());
      }),
      { numRuns: 20 },
    );
  });

  it("圆形边界装得下全部陆地，又不留太多空", async () => {
    await fc.assert(
      fc.property(smallTerrain(8, 5), (terrain) => {
        const reach = landReach(terrain);
        let farthest = 1;
        for (let z = 0; z < terrain.depth; z++) {
          for (let x = 0; x < terrain.width; x++) {
            if (terrain.height(x, z) < terrain.sea) continue;
            for (const [cx, cz] of [[x, z], [x + 1, z], [x, z + 1], [x + 1, z + 1]] as const) {
              farthest = Math.max(farthest, Math.hypot(cx - terrain.width / 2, cz - terrain.depth / 2));
            }
          }
        }
        expect(reach).toBeCloseTo(farthest, 9);
      }),
    );
  });
});
