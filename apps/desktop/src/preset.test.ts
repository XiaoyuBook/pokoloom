import { readDefaultIsland } from "@pokoloom/island-editor/core";
import { expect, it } from "vitest";
import { readPreset } from "./island";
import { loadPreset } from "./preset";

it("随软件发布的默认岛文件在，并且读得懂", async () => {
  const text = await loadPreset();
  expect(readDefaultIsland(text!).unreadLayers).toEqual([]);
  expect(["ready", "blank"]).toContain((await readPreset(loadPreset)).state.state);
});
