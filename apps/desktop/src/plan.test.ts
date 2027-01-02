import { type CatalogJson, layIsland, readDefaultIsland, readIslandMap, readPersonalIsland } from "@pokoloom/island-editor/core";
import { describe, expect, it } from "vitest";
import house from "../../../examples/blueprint_house_5x5x5.json?raw";
import mine from "../../../examples/island_field_test_site.json?raw";
import catalogFile from "../../../tools/catalog/samples/catalog.sample.json";
import { startEditing } from "./plan";

const catalog = catalogFile as unknown as CatalogJson;

describe("在现在用的岛上开始规划", () => {
  it("带着自己核实过的岛数据时可以整栋落位，示意小岛上不行", () => {
    const land = readIslandMap(mine);
    const { session } = startEditing({ catalog, blueprint: null }, land);
    expect(session!.land).not.toBeNull();
    session!.startBuilding(house);
    expect(session!.state.building!.check.issues).toEqual([]);

    const sketch = startEditing({ catalog, blueprint: null }, null).session!;
    expect(sketch.land).toBeNull();
    expect(() => sketch.startBuilding(house)).toThrow(/自己的岛数据/);
  });

  it("只有默认岛、自己一格都没量过时，哪里都放不下", () => {
    const row = (c: string) => Array.from({ length: 32 }, () => c.repeat(32));
    const preset = readDefaultIsland(
      JSON.stringify({
        format: "pokoloom-default-island",
        format_version: "0.1",
        name: "示例",
        chunk_size: 32,
        layers: [
          {
            id: "open-air",
            chunks: [
              {
                east: -32,
                south: 32,
                state: row("c"),
                surface: row("g"),
                height: Array.from({ length: 32 }, () => Array.from({ length: 32 }, () => 4)),
              },
            ],
          },
        ],
      }),
    );
    const bare = startEditing({ catalog, blueprint: null }, layIsland(preset, null)).session!;
    bare.startBuilding(house);
    expect(bare.state.building!.check.issues.map((issue) => issue.kind)).toEqual(["no_site"]);
    expect(bare.confirmBuilding()).toBe(false);

    const own = startEditing({ catalog, blueprint: null }, layIsland(preset, readPersonalIsland(mine))).session!;
    own.startBuilding(house, { east: -11, south: 46 });
    expect(own.state.building!.check.issues).toEqual([]);
    // 占地没问题还不够，要施工规划说能搭才能确认。
    expect(own.confirmBuilding()).toBe(false);
    const quote = { steps: 1, blocks: 1, seconds: 1, energy: 1 };
    own.answerBuilding(own.askBuilding()!.ask, { state: "ok", quote: { build: quote, demolish: quote } });
    expect(own.confirmBuilding()).toBe(true);
  });
});
