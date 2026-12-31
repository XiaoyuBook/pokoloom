import { readFile } from "node:fs/promises";
import * as fc from "fast-check";
import { Box3, BoxGeometry, BufferGeometry, Color, type DataTexture, Group, Material, Matrix4, MeshBasicMaterial, Texture, Vector3 } from "three";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import {
  type AssetPackSource,
  EditorSession,
  PACK_MANIFEST,
  type Placeable,
  Plan,
  ROTATIONS,
  add,
  boxJson,
  cellsOf,
  rotateCell,
  vec,
} from "../src/core";
import { Batch } from "../src/render/Batch";
import { LayerPlane } from "../src/render/LayerPlane";
import { CELL } from "../src/render/materials";
import { boxMatrix, pieceMatrix } from "../src/render/orientation";
import { disposePack, fitModel, loadAssetPack } from "../src/render/packLoader";
import {
  BUILD,
  OVERHANGING,
  type ShapeKind,
  type Solid,
  buildShape,
  defaultColor,
  shapeKey,
  shapeOf,
  solid,
} from "../src/render/shapes";
import type { Roofing } from "../src/render/shapes/model";
import { sheet, slice, tube } from "../src/render/world/sculpt";
import { footprintThumbnail } from "../src/ui/Palette";
import { sampleCatalog, syntheticCatalog } from "./helpers";

const cell = fc.record({
  x: fc.integer({ min: 0, max: 20 }),
  y: fc.integer({ min: 0, max: 20 }),
  z: fc.integer({ min: 0, max: 20 }),
});

describe("画面朝向", () => {
  it("模型的每一格都画在占格表对应的格子里", async () => {
    await fc.assert(
      fc.property(
        fc.constantFrom(
          ...[...syntheticCatalog.placeables.values()].filter(
            (p) => !p.allowedRotations || p.allowedRotations.length === 4,
          ),
        ),
        fc.constantFrom(...ROTATIONS),
        cell,
        cell,
        (p, rotation, origin, offset) => {
          const box = { min: add(origin, offset), size: p.boundsByRotation[rotation] };
          const matrix = pieceMatrix(box, rotation, origin);
          const { x: w, z: d } = p.size;
          for (const c of cellsOf({ min: vec(0, 0, 0), size: p.size })) {
            const drawn = new Vector3(c.x + 0.5 - w / 2, c.y + 0.5, c.z + 0.5 - d / 2).applyMatrix4(
              matrix,
            );
            const at = add(offset, rotateCell(c, p.size, rotation));
            expect(drawn.x).toBeCloseTo(at.x + 0.5, 6);
            expect(drawn.y).toBeCloseTo(at.y + 0.5, 6);
            expect(drawn.z).toBeCloseTo(at.z + 0.5, 6);
          }
        },
      ),
    );
  });

  it("正面依次朝向 +z、-x、-z、+x（俯视顺时针）", () => {
    const box = { min: vec(0, 0, 0), size: vec(1, 1, 1) };
    const fronts = ROTATIONS.map((r) =>
      new Vector3(0, 0, 1)
        .transformDirection(pieceMatrix(box, r, vec(0, 0, 0)))
        .toArray()
        .map((v) => Math.round(v) + 0),
    );
    expect(fronts).toEqual([
      [0, 0, 1],
      [-1, 0, 0],
      [0, 0, -1],
      [1, 0, 0],
    ]);
  });

  it("外框与占用盒重合", () => {
    const matrix = boxMatrix({ min: vec(5, 2, 7), size: vec(3, 1, 2) }, vec(4, 1, 4));
    expect(new Vector3(0, 0, 0).applyMatrix4(matrix).toArray()).toEqual([1, 1, 3]);
    expect(new Vector3(1, 1, 1).applyMatrix4(matrix).toArray()).toEqual([4, 2, 5]);
  });

  it("工作层平面写入区域时保持首个区域优先、不串层且忽略放置区", () => {
    const zone = (
      kind: "keep" | "must_be_empty" | "place",
      min: [number, number, number],
      size: [number, number, number],
    ) => ({
      kind,
      bounds: boxJson({ min: vec(...min), size: vec(...size) }),
    });
    const plan = new Plan(
      sampleCatalog,
      { min: vec(0, 0, 0), size: vec(3, 3, 2) },
      [
        // 无关层放最前面：不得影响第 0 层，也不得让第 1 层被漏写。
        zone("must_be_empty", [0, 2, 0], [3, 1, 2]),
        zone("place", [0, 0, 0], [3, 1, 2]),
        zone("keep", [0, 0, 0], [2, 1, 2]),
        zone("must_be_empty", [1, 0, 0], [2, 1, 2]),
        zone("keep", [0, 1, 0], [3, 1, 2]),
      ],
    );
    const session = new EditorSession(plan);
    const plane = new LayerPlane();
    const cells = () => {
      const tex = plane.mesh.material.uniforms.cells!.value as DataTexture;
      const data = tex.image.data as Uint8Array;
      return [0, 1, 2, 3, 4, 5].map((i) => data[i * 4 + 1]);
    };
    try {
      session.setLayer(0);
      plane.update(session.state);
      expect(plane.mesh.visible).toBe(true);
      // 第 0 层：place 被忽略；keep 覆盖 x=0..1，must_be_empty 覆盖 x=1..2，重叠列 x=1 首个区域 keep 优先。
      expect(cells()).toEqual([CELL.keep, CELL.keep, CELL.mustBeEmpty, CELL.keep, CELL.keep, CELL.mustBeEmpty]);

      session.setLayer(1);
      plane.update(session.state);
      expect(cells()).toEqual(Array(6).fill(CELL.keep));

      session.setLayer(2);
      plane.update(session.state);
      expect(cells()).toEqual(Array(6).fill(CELL.mustBeEmpty));
    } finally {
      plane.dispose();
    }
  });
});

const inside = (box: Box3, size: { x: number; y: number; z: number }) => {
  const e = 1e-5;
  return (
    box.min.x >= -size.x / 2 - e &&
    box.max.x <= size.x / 2 + e &&
    box.min.y >= -e &&
    box.max.y <= size.y + e &&
    box.min.z >= -size.z / 2 - e &&
    box.max.z <= size.z / 2 + e
  );
};

describe("默认外观", () => {
  it("超大缩略图只画受限外框", () => {
    const thumb = footprintThumbnail({ x: Number.MAX_SAFE_INTEGER, z: Number.MAX_SAFE_INTEGER });
    expect(thumb.grid).toBe("");
    expect(thumb.width).toBe(22);
    expect(thumb.depth).toBe(22);
  });

  it("属性：任意百万级缩略图尺寸都保持固定外框预算", async () => {
    await fc.assert(
      fc.asyncProperty(
        fc.integer({ min: 1, max: 1_000_000 }),
        fc.integer({ min: 1, max: 1_000_000 }),
        async (x, z) => {
          const thumb = footprintThumbnail({ x, z });
          expect(thumb.width).toBeGreaterThanOrEqual(2);
          expect(thumb.width).toBeLessThanOrEqual(22);
          expect(thumb.depth).toBeGreaterThanOrEqual(2);
          expect(thumb.depth).toBeLessThanOrEqual(22);
          if (Math.max(x, z) > 11) expect(thumb.grid).toBe("");
        },
      ),
      { numRuns: 100 },
    );
  });

  it("释放素材包时关闭 glTF 和贴图的 ImageBitmap", () => {
    const close = vi.fn();
    const modelTexture = new Texture({ close } as unknown as ImageBitmap);
    const material = new MeshBasicMaterial({ map: modelTexture });
    const geometry = new BoxGeometry();
    disposePack({
      name: "test",
      assets: new Map([["test:a", { model: [{ geometry, material }] }]]),
      issues: [],
      icons: null,
    });
    expect(close).toHaveBeenCalledOnce();
  });

  it("Batch 释放或扩容时只释放实例缓冲，不误删仍在共享的顶点与索引缓冲", () => {
    const shared = new BoxGeometry(1, 1, 1);
    const material = new MeshBasicMaterial();
    const events: { hasShared: boolean }[] = [];
    const origDispose = BufferGeometry.prototype.dispose;
    const spy = vi.spyOn(BufferGeometry.prototype, "dispose").mockImplementation(function (this: BufferGeometry) {
      if (this !== shared) {
        const hasShared =
          this.index !== null || Object.keys(this.attributes).some((name) => name !== "info");
        events.push({ hasShared });
      }
      origDispose.call(this);
    });
    try {
      const parent = new Group();
      const kept = new Batch(parent, [{ geometry: shared, material }], () => {});
      const transient = new Batch(parent, [{ geometry: shared, material }], () => {});
      const matrix = new Matrix4();
      const color = new Color(0xffffff);
      // 触发一次扩容（>16）与一次临时批次释放：均有存活引用，绝不能带上共享属性/索引。
      for (let i = 0; i < 20; i++) kept.add(i, matrix, color);
      transient.add(1, matrix, color);
      transient.dispose();
      expect(events).toHaveLength(2);
      expect(events.every((e) => !e.hasShared)).toBe(true);
      // 最后一个引用离开时归还共享缓冲，避免显存泄漏。
      kept.dispose();
      expect(events.at(-1)?.hasShared).toBe(true);
      expect(shared.index).not.toBeNull();
      expect(shared.getAttribute("position")).toBeDefined();
    } finally {
      spy.mockRestore();
      shared.dispose();
      material.dispose();
    }
  });

  it("属性：多批次共享同一几何体并任意增删扩容释放时，仍有存活引用绝不释放共享缓冲，最后释放时归还", async () => {
    const shared = new BoxGeometry(1, 1, 1);
    const material = new MeshBasicMaterial();
    let liveRefs = 0;
    let premature = 0;
    let finalRelease = 0;
    const origDispose = BufferGeometry.prototype.dispose;
    const spy = vi.spyOn(BufferGeometry.prototype, "dispose").mockImplementation(function (this: BufferGeometry) {
      if (this !== shared) {
        const hasShared =
          this.index !== null || Object.keys(this.attributes).some((name) => name !== "info");
        if (liveRefs > 0 && hasShared) premature++;
        if (liveRefs === 0 && hasShared) finalRelease++;
      }
      origDispose.call(this);
    });
    const op = fc.oneof(
      fc.record({ kind: fc.constant("create"), slot: fc.nat(3) }),
      fc.record({ kind: fc.constant("add"), slot: fc.nat(3), count: fc.integer({ min: 1, max: 20 }) }),
      fc.record({ kind: fc.constant("remove"), slot: fc.nat(3) }),
      fc.record({ kind: fc.constant("dispose"), slot: fc.nat(3) }),
    );
    try {
      await fc.assert(
        fc.property(fc.array(op, { minLength: 4, maxLength: 30 }), (ops) => {
          premature = 0;
          finalRelease = 0;
          liveRefs = 0;
          let createdAny = false;
          const parent = new Group();
          const batches = new Map<number, { batch: Batch; ids: number[] }>();
          let nextId = 1;
          const matrix = new Matrix4();
          const color = new Color(0xffffff);
          for (const step of ops) {
            if (step.kind === "create") {
              const prev = batches.get(step.slot);
              if (prev) {
                liveRefs--;
                prev.batch.dispose();
              }
              liveRefs++;
              createdAny = true;
              batches.set(step.slot, {
                batch: new Batch(parent, [{ geometry: shared, material }], () => {}),
                ids: [],
              });
            } else if (step.kind === "add") {
              const entry = batches.get(step.slot);
              if (entry) {
                for (let i = 0; i < step.count; i++) {
                  const id = nextId++;
                  entry.batch.add(id, matrix, color);
                  entry.ids.push(id);
                }
              }
            } else if (step.kind === "remove") {
              const entry = batches.get(step.slot);
              const id = entry?.ids.pop();
              if (entry && id !== undefined) entry.batch.remove(id);
            } else if (step.kind === "dispose") {
              const prev = batches.get(step.slot);
              if (prev) {
                liveRefs--;
                prev.batch.dispose();
                batches.delete(step.slot);
              }
            }
          }
          for (const { batch } of batches.values()) {
            liveRefs--;
            batch.dispose();
          }
          expect(premature).toBe(0);
          if (createdAny) expect(finalRelease).toBeGreaterThanOrEqual(1);
        }),
        { numRuns: 40 },
      );
    } finally {
      spy.mockRestore();
      shared.dispose();
      material.dispose();
    }
  });

  const named = (name: string, size = vec(1, 1, 1), category = "杂货"): Placeable => ({
    id: name,
    assetKey: `t:${name}`,
    name,
    category,
    size,
    boundsByRotation: { 0: size, 90: size, 180: size, 270: size },
    allowedRotations: null,
    paintParts: [],
    patternParts: [],
  });
  const plain = (kind: ShapeKind, roofing?: Roofing) =>
    ({ kind, tile: "plain", sure: true, mount: "floor", ...(roofing && { roofing }) }) as const;
  /** 树冠和伞面每边最多伸出占地短边的六成，其余形体不能超出目录尺寸。 */
  const check = (shape: Solid, [x, y, z]: readonly [number, number, number]) => {
    const geometry = buildShape(shape, vec(x, y, z));
    geometry.computeBoundingBox();
    const over = OVERHANGING.has(shape.kind) ? 1.2 * Math.min(x, z) : 0;
    expect(geometry.boundingBox!.isEmpty()).toBe(false);
    expect(inside(geometry.boundingBox!, { x: x + over, y, z: z + over })).toBe(true);
    const corners = geometry.index?.count ?? geometry.getAttribute("position").count;
    expect(corners / 3).toBeLessThan(9000);
    for (const name of ["position", "normal", "color", "paint"]) {
      expect(geometry.getAttribute(name).array.every(Number.isFinite), name).toBe(true);
    }
    geometry.dispose();
  };
  const KINDS = Object.keys(BUILD) as ShapeKind[];
  const side = fc.integer({ min: 1, max: 6 });
  const roofing = fc.constantFrom(undefined, "barrel", "roll", "slab", "scale", "cloth" as const);

  it.each(KINDS)("形体 %s 在各种尺寸下都不超出占地，也不会画得太细", async (kind) => {
    await fc.assert(
      fc.property(fc.tuple(side, side, side), roofing, (size, tiles) => check(plain(kind, tiles), size)),
      { numRuns: 12 },
    );
  });
  it("目录里的尺寸再大，面数也不跟着涨", async () => {
    // 目录允许任意 32 位的尺寸。列表里没有图标的物件不用放下就会生成形体。
    const huge = fc.oneof(
      fc.integer({ min: 1, max: 40 }),
      fc.constantFrom(1024, 50_000, 0xffffffff),
      fc.integer({ min: 1, max: 0xffffffff }),
    );
    const check = (kind: ShapeKind, tiles: Roofing | undefined, [x, y, z]: [number, number, number]) => {
      const geometry = buildShape(plain(kind, tiles), vec(x, y, z));
      expect((geometry.index?.count ?? geometry.getAttribute("position").count) / 3).toBeLessThan(12_000);
      for (const name of ["position", "normal"]) {
        expect(geometry.getAttribute(name).array.every(Number.isFinite), name).toBe(true);
      }
      geometry.computeBoundingBox();
      const { min, max } = geometry.boundingBox!;
      const least = Math.min((max.x - min.x) / x, (max.y - min.y) / y, (max.z - min.z) / z);
      expect(least).toBeGreaterThan(0);
      if (OVERHANGING.has(kind)) return;
      const most = Math.max((max.x - min.x) / x, max.y / y, (max.z - min.z) / z);
      expect(most).toBeLessThan(1 + 1e-4);
    };
    for (const kind of KINDS) check(kind, undefined, [50_000, 1, 1]);
    await fc.assert(
      fc.property(fc.constantFrom(...KINDS), roofing, fc.tuple(huge, huge, huge), check),
      { numRuns: 300 },
    );
  }, 60_000);

  it("简洁模式把 1×1×1 默认方块从 108 面降到 12 面，草皮降到 24 面，且所有形体仍在占格内", () => {
    const tris = (g: BufferGeometry) => (g.index?.count ?? g.getAttribute("position").count) / 3;
    const detailed = buildShape(plain("block"), vec(1, 1, 1), false);
    const simple = buildShape(plain("block"), vec(1, 1, 1), true);
    expect(tris(detailed)).toBe(108);
    expect(tris(simple)).toBe(12);
    detailed.dispose();
    simple.dispose();

    const turfDetailed = buildShape(plain("turf"), vec(1, 1, 1), false);
    const turfSimple = buildShape(plain("turf"), vec(1, 1, 1), true);
    expect(tris(turfDetailed)).toBe(216);
    expect(tris(turfSimple)).toBe(24);
    turfDetailed.dispose();
    turfSimple.dispose();

    for (const kind of KINDS) {
      const g = buildShape(plain(kind), vec(1, 1, 1), true);
      g.computeBoundingBox();
      const over = OVERHANGING.has(kind) ? 1.2 : 0;
      expect(inside(g.boundingBox!, { x: 1 + over, y: 1, z: 1 + over }), kind).toBe(true);
      g.dispose();
    }
  });
  // 曾经超出占地、或者面数过多的形体和尺寸。
  it.each<[ShapeKind, [number, number, number], Roofing?]>([
    ["cabinet", [1, 1, 1]],
    ["cabinet", [1, 1, 6]],
    ["hangingLamp", [2, 1, 2]],
    ["balloon", [2, 1, 2]],
    ["figure", [1, 1, 1]],
    ["palm", [2, 4, 2]],
    ["shelf", [6, 6, 1]],
    ["house", [1, 3, 1]],
    ["house", [6, 1, 11]],
    ["house", [16, 1, 16]],
    ["crystal", [1, 6, 1]],
    ["crystal", [16, 1, 16]],
    ["crystal", [1024, 1, 16]],
    ["icicle", [6, 1, 6]],
    ["spires", [6, 1, 6]],
    ["stump", [7, 1, 7]],
    ["stump", [16, 1, 16]],
    ["stump", [7, 1, 1024]],
    ["stump", [1024, 1, 1024]],
    ["vine", [1, 1, 1]],
    ["valley", [6, 6, 6], "scale"],
  ])("%s 在 %j 时曾经出错", (kind, size, tiles) => check(plain(kind, tiles), size));

  it.each([...sampleCatalog.placeables.values()].map((p) => [p.name, p] as const))(
    "样本目录里的「%s」不超出目录尺寸",
    (_name, p) => check(solid(shapeOf(p), defaultColor(p)), [p.size.x, p.size.y, p.size.z]),
  );
  it("前后走向的管子有粗细，不会被压扁", async () => {
    // 曾经用 +z 作参照方向，管子正好也朝 +z 时算出零向量，画面上什么都没有。
    await fc.assert(
      fc.property(fc.integer({ min: 0, max: 63 }), fc.integer({ min: 1, max: 63 }), (a, b) => {
        const [turn, tilt] = [(a / 64) * Math.PI * 2, (b / 64) * Math.PI];
        const axis = new Vector3().setFromSphericalCoords(1, tilt, turn);
        thick(axis);
      }),
    );
    for (const axis of [new Vector3(0, 0, 1), new Vector3(0, 0, -1), new Vector3(1, 0, 0), new Vector3(0, 1, 0)]) {
      thick(axis);
    }
    function thick(axis: Vector3): void {
      const g = tube([new Vector3(), axis.clone().multiplyScalar(4)], [0.5, 0.5], 12);
      const position = g.getAttribute("position");
      for (let i = 0; i < position.count; i++) {
        const p = new Vector3().fromBufferAttribute(position, i);
        const off = p.addScaledVector(axis, -p.dot(axis)).length();
        expect(off).toBeCloseTo(0.5, 4);
      }
    }
  });
  it("切开后两半拼回原样，都在平面的正确一侧", async () => {
    await fc.assert(
      fc.property(fc.integer({ min: 0, max: 359 }), (degrees) => {
        const a = (degrees / 180) * Math.PI;
        const normal = new Vector3(Math.cos(a), 0, Math.sin(a));
        const whole = () => sheet(4, 4, (i, j) => new Vector3(i / 3 - 0.5, 0, 0.5 - j / 3));
        const halves = [slice(whole(), normal), slice(whole(), normal.clone().negate())];
        halves.forEach((g, k) => {
          const position = g.getAttribute("position");
          for (let i = 0; i < position.count; i++) {
            const far = new Vector3().fromBufferAttribute(position, i).dot(normal);
            expect(k === 0 ? far : -far).toBeGreaterThan(-1e-6);
          }
        });
        expect(area(halves[0]!) + area(halves[1]!)).toBeCloseTo(1, 4);
      }),
    );
    function area(g: BufferGeometry): number {
      const at = (i: number) => new Vector3().fromBufferAttribute(g.getAttribute("position"), g.index!.getX(i));
      let sum = 0;
      for (let i = 0; i < g.index!.count; i += 3) {
        sum += at(i + 1).sub(at(i)).cross(at(i + 2).sub(at(i))).length() / 2;
      }
      return sum;
    }
  });
  it("外观只看名称、分类和尺寸，同样的外观合成一批", () => {
    const at = (name: string) =>
      shapeKey(solid(shapeOf(named(name)), defaultColor(named(name))), vec(1, 1, 1));
    expect(at("木椅子")).toBe(at("木椅子"));
    expect(at("木椅子")).not.toBe(at("木桌子"));
    expect(defaultColor(named("红砖")).getHex()).toBe(defaultColor(named("红砖")).getHex());
    expect(defaultColor(named("红砖")).getHex()).not.toBe(defaultColor(named("蓝砖")).getHex());
  });
  // 反例：本机目录里地形方块的分类写作“自然方块”。只认“方块”两个字时，草原草皮画成一丛草，普通土画成木箱。
  it("分类写作“自然方块”的也是整格方块，不按名称画成草、石头或木箱", () => {
    for (const name of ["草原草皮", "普通土", "白色岩石", "苔土", "冰块", "铜矿石"]) {
      const natural = shapeOf(named(name, vec(1, 1, 1), "自然方块"));
      expect([name, natural]).toEqual([name, shapeOf(named(name, vec(1, 1, 1), "方块"))]);
      expect(["block", "turf"]).toContain(natural.kind);
    }
    // 别的分类照旧按名称挑形状。
    expect(shapeOf(named("草丛", vec(1, 1, 1), "自然")).kind).toBe("tallGrass");
  });
  it("名称里有“水”或“海”，但说的不是水的，不涂成水的颜色", () => {
    const blue = (name: string) => {
      const { r, b } = defaultColor(named(name));
      return b > r * 1.3;
    };
    expect(["水", "海水", "蓝砖"].map(blue)).toEqual([true, true, true]);
    for (const name of ["湿润的田地土", "水泥管", "海边的沙子", "水平石头屋顶"]) {
      expect([name, blue(name)]).toEqual([name, false]);
    }
  });
});

describe("载入素材包", () => {
  // Node 没有 ProgressEvent，Three.js 读取数据时会用到。
  beforeAll(() => vi.stubGlobal("ProgressEvent", class extends Event {}));
  afterEach(() => vi.restoreAllMocks());

  const root = new URL("../demo/sample-pack/", import.meta.url);
  const onDisk: AssetPackSource = {
    read: (path) =>
      readFile(new URL(path, root)).then(
        (bytes) => new Blob([bytes]),
        () => null,
      ),
  };
  const files = (entries: Record<string, string | object | ArrayBuffer>): AssetPackSource => ({
    async read(path) {
      const value = entries[path];
      if (value === undefined) return null;
      if (typeof value === "string" || value instanceof ArrayBuffer) return new Blob([value]);
      return new Blob([JSON.stringify(value)]);
    },
  });
  const glb = (json: object): ArrayBuffer => {
    const body = new TextEncoder().encode(JSON.stringify(json));
    const length = (body.length + 3) & ~3;
    const bytes = new Uint8Array(20 + length);
    const view = new DataView(bytes.buffer);
    view.setUint32(0, 0x46546c67, true);
    view.setUint32(4, 2, true);
    view.setUint32(8, bytes.byteLength, true);
    view.setUint32(12, length, true);
    view.setUint32(16, 0x4e4f534a, true);
    bytes.set(body, 20);
    bytes.fill(0x20, 20 + body.length);
    return bytes.buffer;
  };
  const pack = (assets: object) => ({
    format: "pokoloom-asset-pack",
    format_version: "0.1",
    name: "测试",
    assets,
  });

  it("随附的示例模型可用，缩放后不超出目录尺寸", async () => {
    const { assets, issues } = await loadAssetPack(
      onDisk,
      new Set(["pokopia:sample/wall_lamp_01"]),
    );
    expect(issues).toEqual([]);
    const model = assets.get("pokopia:sample/wall_lamp_01")!.model!;
    for (const size of [vec(1, 1, 1), vec(3, 1, 2), vec(1, 5, 1)]) {
      const bounds = new Box3();
      for (const { geometry } of fitModel(model, size)) {
        geometry.computeBoundingBox();
        bounds.union(geometry.boundingBox!);
      }
      expect(inside(bounds, size)).toBe(true);
    }
  });

  it("越权引用、缺文件和损坏的素材各自退回，不影响其他项，也不发出外部请求", async () => {
    const fetched = vi.spyOn(globalThis, "fetch");
    const read = vi.fn(
      files({
        [PACK_MANIFEST]: pack({
          "t:good": { color: "#102030" },
          "t:missing": { texture: "a.png" },
          "t:escape": { model: "../a.gltf" },
          "t:remote": { model: "remote.gltf" },
          "t:nested": { model: "nested.gltf" },
          "t:broken": { model: "broken.gltf" },
          "t:unwanted": { texture: "unwanted.png" },
        }),
        "remote.gltf": {
          asset: { version: "2.0" },
          buffers: [{ uri: "https://example.test/a.bin" }],
        },
        "nested.gltf": { asset: { version: "2.0" }, images: [{ uri: "%2e%2e/secret.png" }] },
        "broken.gltf": "not json",
      }).read,
    );
    const keys = ["good", "missing", "escape", "remote", "nested", "broken"].map((k) => `t:${k}`);
    const { assets, issues } = await loadAssetPack({ read }, new Set(keys));
    expect([...assets.keys()]).toEqual(["t:good"]);
    expect(issues.map((i) => i.assetKey)).toEqual(keys.slice(1).sort());
    expect(fetched).not.toHaveBeenCalled();
    expect(read.mock.calls.map(([path]) => path).some((path) => /\.\.|unwanted|:/.test(path))).toBe(false);
  });

  it("没有清单时整个包无效", async () => {
    await expect(loadAssetPack(files({}), new Set())).rejects.toThrow(PACK_MANIFEST);
  });

  it("不接触计划：载入前后占格相同", async () => {
    const plan = new Plan(sampleCatalog, { min: vec(0, 0, 0), size: vec(4, 1, 4) });
    plan.commit([], [{ placeableId: "furn_bench_2x1x1", at: vec(1, 0, 1), rotation: 90 }]);
    const before = plan.toBlueprint();
    await loadAssetPack(
      onDisk,
      new Set([...sampleCatalog.placeables.values()].map((p) => p.assetKey)),
    );
    expect(plan.toBlueprint()).toEqual(before);
  });

  it("素材模型在后续素材失败时回滚已创建的几何和材质", async () => {
    const geometryDispose = vi.spyOn(BufferGeometry.prototype, "dispose");
    const materialDispose = vi.spyOn(Material.prototype, "dispose");
    const manifest = pack({
      "t:model-and-missing-texture": { model: "models/lamp.gltf", texture: "missing.png" },
    });
    const { assets, issues } = await loadAssetPack(
      files({
        [PACK_MANIFEST]: manifest,
        "models/lamp.gltf": await (await onDisk.read("models/lamp.gltf"))!.text(),
        "models/lamp.bin": await (await onDisk.read("models/lamp.bin"))!.arrayBuffer(),
      }),
      new Set(["t:model-and-missing-texture"]),
    );
    expect(assets.size).toBe(0);
    expect(issues).toHaveLength(1);
    expect(geometryDispose).toHaveBeenCalled();
    expect(materialDispose).toHaveBeenCalled();
  });

  it("GLB 外部 URI、超大文件和超三角模型都退回为素材问题", async () => {
    const tooMany = 50_001 * 3;
    const bytes = new Uint8Array(tooMany * 4 + 36);
    const view = new DataView(bytes.buffer);
    for (let i = 0; i < tooMany; i += 3) {
      view.setUint32(i * 4, 0, true);
      view.setUint32((i + 1) * 4, 1, true);
      view.setUint32((i + 2) * 4, 2, true);
    }
    view.setFloat32(tooMany * 4, 0, true);
    view.setFloat32(tooMany * 4 + 4, 0, true);
    view.setFloat32(tooMany * 4 + 8, 0, true);
    view.setFloat32(tooMany * 4 + 12, 1, true);
    view.setFloat32(tooMany * 4 + 16, 0, true);
    view.setFloat32(tooMany * 4 + 20, 0, true);
    view.setFloat32(tooMany * 4 + 24, 0, true);
    view.setFloat32(tooMany * 4 + 28, 1, true);
    view.setFloat32(tooMany * 4 + 32, 0, true);
    const data = `data:application/octet-stream;base64,${Buffer.from(bytes).toString("base64")}`;
    const hugeModel = {
      asset: { version: "2.0" },
      scene: 0,
      scenes: [{ nodes: [0] }],
      nodes: [{ mesh: 0 }],
      meshes: [{ primitives: [{ attributes: { POSITION: 1 }, indices: 0 }] }],
      buffers: [{ uri: data, byteLength: bytes.byteLength }],
      bufferViews: [
        { buffer: 0, byteOffset: 0, byteLength: tooMany * 4 },
        { buffer: 0, byteOffset: tooMany * 4, byteLength: 36 },
      ],
      accessors: [
        { bufferView: 0, componentType: 5125, count: tooMany, type: "SCALAR" },
        { bufferView: 1, componentType: 5126, count: 3, type: "VEC3" },
      ],
    };
    const source = files({
      [PACK_MANIFEST]: pack({
        "t:glb": { model: "model.glb" },
        "t:large": { texture: "large.png" },
        "t:triangles": { model: "huge.gltf" },
      }),
      "model.glb": glb({ asset: { version: "2.0" }, buffers: [{ uri: "external.bin" }] }),
      "large.png": new ArrayBuffer(32 * 1024 * 1024 + 1),
      "huge.gltf": JSON.stringify(hugeModel),
    });
    const { assets, issues } = await loadAssetPack(
      source,
      new Set(["t:glb", "t:large", "t:triangles"]),
    );
    expect(assets.size).toBe(0);
    const byKey = (key: string) => issues.find((issue) => issue.assetKey === `t:${key}`)?.message ?? "";
    expect(byKey("glb")).toMatch(/外部文件/);
    expect(byKey("large")).toMatch(/文件过大/);
    expect(byKey("triangles")).toMatch(/50000/);
  });
});
