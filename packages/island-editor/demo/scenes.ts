import {
  type AssetPackSource,
  type Catalog,
  EditorSession,
  PACK_MANIFEST,
  type Rotation,
  type SiteObservation,
  layIsland,
  readDefaultIsland,
  readField,
  readIslandMap,
  readPersonalIsland,
  tile,
  vec,
} from "../src";
import fieldFile from "../../../examples/field_test_site.json?raw";
import placedFile from "../../../examples/island_field_test_site.json?raw";
import scanFile from "./data/sim-island-128.json?raw";
import { hamlet } from "./hamlet";
import { demoLayers } from "./layers";
import type { LocalData } from "./local";
import { mirrorTile } from "./mirrorTile";

export const SCENES = {
  hamlet: "小岛上的村庄",
  island: "示意小岛",
  empty: "空平台",
  village: "有建筑",
  site: "有现场核对结果（模拟）",
  field: "施工场地（实地量出）",
  placing: "施工场地的岛模型（可试整栋拖动）",
  local: "本机的默认岛＋我的数据",
  preset: "只有默认岛（模拟）",
  layers: "默认岛＋我的数据（模拟）",
  scan: "模拟扫描的岛（128×128）",
  wide: "模拟扫描的岛（384×384，拼出来的）",
  stress: "20,000 个方块",
} as const;
export type SceneName = keyof typeof SCENES;

export function buildScene(name: SceneName, catalog: Catalog, local: LocalData | null): EditorSession {
  if (name === "local") {
    const mine = local?.mine ? readPersonalIsland(local.mine) : null;
    return EditorSession.field(catalog, layIsland(readDefaultIsland(local!.preset!), mine));
  }
  if (name === "stress") return stress(catalog);
  if (name === "island") return EditorSession.island(catalog);
  if (name === "field") return EditorSession.field(catalog, readField(fieldFile));
  // 示例场地转成的岛模型：带着量过的场地，可以选 examples/blueprint_house_5x5x5.json 试整栋拖动和占地检查。
  // 演示页没有施工规划可问，确认不了。
  if (name === "placing") return EditorSession.field(catalog, readIslandMap(placedFile));
  if (name === "preset" || name === "layers") {
    const { preset, mine } = demoLayers(scanFile);
    const own = name === "layers" ? readPersonalIsland(mine) : null;
    return EditorSession.field(catalog, layIsland(readDefaultIsland(preset), own));
  }
  if (name === "scan") return EditorSession.field(catalog, readIslandMap(scanFile));
  if (name === "wide") return EditorSession.field(catalog, readIslandMap(mirrorTile(scanFile, 3)));
  if (name === "hamlet") return hamlet(catalog);
  const session = EditorSession.empty(catalog, vec(24, 8, 24));
  if (name !== "empty") village(session);
  if (name === "site") session.setSite(SITE);
  return session;
}

function village(session: EditorSession): void {
  const { plan } = session.state;
  const area = (id: string, min: [number, number, number], size: [number, number, number]) => {
    const p = plan.catalog.placeables.get(id)!;
    ensure(plan.commit([], tile(p, { min: vec(...min), size: vec(...size) }, 0, 1e5)!));
  };
  const put = (id: string, x: number, y: number, z: number, rotation: Rotation = 0) =>
    ensure(plan.commit([], [{ placeableId: id, at: vec(x, y, z), rotation }]));
  const ensure = ({ problems }: { problems: readonly { message: string }[] }) => {
    if (problems[0]) throw new Error(problems[0].message);
  };

  area("blk_brick", [5, 0, 6], [12, 1, 10]);
  area("blk_paint_tile", [9, 0, 16], [3, 1, 5]);
  // 房屋：三面墙，正面留门。
  area("blk_brick", [5, 1, 6], [6, 3, 1]);
  area("blk_brick", [5, 1, 7], [1, 3, 5]);
  area("blk_brick", [10, 1, 7], [1, 3, 5]);
  area("blk_paint_tile", [5, 4, 6], [6, 1, 6]);
  put("furn_table_2x1x2", 7, 1, 8);
  put("set_gazebo_01", 13, 1, 7);
  put("furn_bench_2x1x1", 12, 1, 12, 0);
  put("furn_bench_2x1x1", 15, 1, 12, 90);
  put("furn_bench_2x1x1", 12, 1, 14, 180);
  put("furn_bench_2x1x1", 10, 1, 13, 270);
  for (const x of [8, 12]) {
    put("decor_stone_dup", x, 0, 17);
    put("decor_stone_dup", x, 0, 20);
  }
  for (let x = 0; x < 8; x++) put("path_fence_link", x, 0, 21);
  for (let x = 13; x < 21; x++) put("path_fence_link", x, 0, 21);
  put("wall_lamp_01", 7, 3, 12, 0);
}

const SITE: SiteObservation = {
  confirmed: [{ min: vec(5, 0, 6), size: vec(12, 1, 6) }],
  empty: [
    { min: vec(0, 0, 0), size: vec(24, 1, 5) },
    { min: vec(5, 0, 12), size: vec(12, 1, 2) },
  ],
};

function stress(catalog: Catalog): EditorSession {
  const session = EditorSession.empty(catalog, vec(100, 8, 100));
  const [a, b] = ["blk_brick", "blk_paint_tile"].map((id) => catalog.placeables.get(id)!);
  const drafts = [...Array(20_000).keys()].map((i) => ({
    placeableId: (i % 7 < 4 ? a! : b!).id,
    at: vec(i % 100, Math.floor(i / 10_000), Math.floor(i / 100) % 100),
    rotation: 0 as const,
  }));
  session.state.plan.commit([], drafts);
  return session;
}

const packFiles = import.meta.glob("./sample-pack/**/*", {
  query: "?url",
  import: "default",
  eager: true,
}) as Record<string, string>;

/** 随仓库提供的原创示例。 */
export const samplePack: AssetPackSource = {
  async read(path) {
    const url = packFiles[`./sample-pack/${path}`];
    return url === undefined ? null : (await fetch(url)).blob();
  },
};

/** 故意缺文件、损坏和越权的素材包，用来检查退回默认外观的提示。 */
export const brokenPack: AssetPackSource = {
  async read(path) {
    if (path === PACK_MANIFEST) {
      return new Blob([
        JSON.stringify({
          format: "pokoloom-asset-pack",
          format_version: "0.1",
          name: "有问题的示例",
          assets: {
            "pokopia:sample/blk_brick": { texture: "textures/not-there.png" },
            "pokopia:sample/blk_paint_tile": { texture: "textures/damaged.png" },
            "pokopia:sample/furn_table_2x1x2": { model: "../outside.gltf" },
            "pokopia:sample/decor_stone_dup": { color: "#7f93a8" },
            "pokopia:sample/set_gazebo_01": { color: "#889988", dimensions: 1 },
          },
        }),
      ]);
    }
    return path === "textures/damaged.png" ? new Blob(["not an image"]) : null;
  },
};
