import sampleJson from "../../../tools/catalog/samples/catalog.sample.json";
import * as fc from "fast-check";
import { type Catalog, type CatalogJson, Terrain, readCatalog } from "../src/core";
import loomCore from "./fixtures/loom-core.json";

export const sampleCatalog: Catalog = readCatalog(sampleJson as unknown as CatalogJson);

const ALLOWED: Record<string, number[] | null> = {
  none: [0],
  "2_way": [0, 90],
  "4_way": [0, 90, 180, 270],
  unknown: null,
};

/** 生成 fixtures/loom-core.json 时交给 loom_core 的同一份合成目录。 */
export const syntheticCatalog: Catalog = readCatalog({
  schema_version: "1.0.0",
  catalog_id: "synthetic-sizes",
  catalog_version: "1",
  coordinate_system: { rotation_axis: "y_cw" },
  placeables: loomCore.placeables.map(({ id, mode, size: [w, h, d] }) => {
    const dims = { width: w!, height: h!, depth: d! };
    const turned = mode === "none" ? dims : { width: d!, height: h!, depth: w! };
    return {
      id,
      asset_key: `test:${id}`,
      names: { zh: id },
      category: null,
      disambiguation: null,
      dimensions: dims,
      rotation: {
        allowed_rotations: ALLOWED[mode]!,
        bounds_by_deg: { 0: dims, 90: turned, 180: dims, 270: turned },
      },
      paint_parts: [1, 2],
      pattern_parts: [],
    };
  }),
});

/** 随意起伏、带积水的小地形，海面在第 2 层。 */
export const smallTerrain = (side = 6, peak = 5): fc.Arbitrary<Terrain> =>
  fc
    .record({ width: fc.integer({ min: 1, max: side }), depth: fc.integer({ min: 1, max: side }) })
    .chain(({ width, depth }) => {
      const cells = (max: number) =>
        fc.uint8Array({ minLength: width * depth, maxLength: width * depth, max });
      return fc
        .record({ ground: cells(peak), wet: cells(3), surface: cells(4) })
        .map(({ ground, wet, surface }) => {
          // 约四分之一的列有水，水面高出地面一到三格。
          const water = ground.map((h, i) => (wet[i] === 0 ? h + 1 + (i % 3) : 0));
          return new Terrain({
            name: "测试",
            width,
            depth,
            ground,
            water,
            surface,
            sea: 2,
            floor: 0,
            places: [],
            decor: [],
          });
        });
    });
