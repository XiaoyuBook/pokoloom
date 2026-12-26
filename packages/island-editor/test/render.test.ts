import { readFile } from "node:fs/promises";
import * as fc from "fast-check";
import { Box3, BoxGeometry, BufferGeometry, Material, MeshBasicMaterial, Texture, Vector3 } from "three";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import {
  type AssetPackSource,
  PACK_MANIFEST,
  Plan,
  ROTATIONS,
  add,
  cellsOf,
  rotateCell,
  vec,
} from "../src/core";
import { boxMatrix, pieceMatrix } from "../src/render/orientation";
import { disposePack, fitModel, loadAssetPack } from "../src/render/packLoader";
import { writeZoneCells } from "../src/render/IslandView";
import { MAX_FENCE_POSTS, buildShape, shapeKind } from "../src/render/shapes";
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
  it("超大缩略图只画受限外框，栅栏立柱数量有上限", () => {
    const thumb = footprintThumbnail({ x: Number.MAX_SAFE_INTEGER, z: Number.MAX_SAFE_INTEGER });
    expect(thumb.grid).toBe("");
    expect(thumb.width).toBe(22);
    expect(thumb.depth).toBe(22);
    const shape = buildShape("fence", vec(1_000_000, 2, 1));
    expect(shape.getAttribute("position")!.count).toBeLessThan(MAX_FENCE_POSTS * 100);
    shape.dispose();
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
    await fc.assert(
      fc.asyncProperty(fc.constantFrom(1, 11, 12, 64, 65, 1024, 1025, 50_000), async (width) => {
        const shape = buildShape("fence", vec(width, 2, 1));
        shape.computeBoundingBox();
        expect(inside(shape.boundingBox!, vec(width, 2, 1))).toBe(true);
        expect(shape.getAttribute("position")!.count).toBeLessThan(MAX_FENCE_POSTS * 100);
        shape.dispose();
      }),
    );
  });

  it("分层区域写入保持首个区域优先且不扫描无关层", () => {
    const data = new Uint8Array(3 * 2 * 4);
    writeZoneCells(
      data,
      { x: 3, z: 2 },
      vec(0, 0, 0),
      0,
      [
        { kind: 3, box: { min: vec(0, 1, 0), size: vec(3, 1, 2) } },
        { kind: 1, box: { min: vec(0, 0, 0), size: vec(2, 1, 2) } },
        { kind: 2, box: { min: vec(1, 0, 0), size: vec(2, 1, 2) } },
      ],
    );
    expect([0, 1, 2, 3, 4, 5].map((i) => data[i * 4 + 1])).toEqual([1, 1, 2, 1, 1, 2]);
    writeZoneCells(data, { x: 3, z: 2 }, vec(0, 0, 0), 1, [
      // Put an unrelated layer first: a regression that only checks the
      // first zone would incorrectly leave the target layer empty.
      { kind: 1, box: { min: vec(0, 2, 0), size: vec(3, 1, 2) } },
      { kind: 3, box: { min: vec(0, 1, 0), size: vec(3, 1, 2) } },
    ]);
    expect([0, 1, 2, 3, 4, 5].map((i) => data[i * 4 + 1])).toEqual([3, 3, 3, 3, 3, 3]);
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

  it.each([...sampleCatalog.placeables.values()].map((p) => [p.name, p] as const))(
    "%s 不超出目录尺寸",
    (_name, p) => {
      const shape = buildShape(shapeKind(p), p.size);
      shape.computeBoundingBox();
      expect(inside(shape.boundingBox!, p.size)).toBe(true);
    },
  );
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
