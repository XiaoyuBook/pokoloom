// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { AssetPackSource, IconStore } from "../src/core";
import { useIconPack } from "../src/icons";
import { memoryPack } from "./icons";

afterEach(() => vi.restoreAllMocks());

it("换素材包和离开页面时，各自的图标都被释放", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const seen: IconStore[] = [];
  function Page({ source }: { source: AssetPackSource | null }) {
    const { icons } = useIconPack(source);
    if (icons && !seen.includes(icons)) {
      seen.push(icons);
      vi.spyOn(icons, "dispose");
    }
    return null;
  }
  const root = createRoot(document.createElement("div"));
  const show = async (source: AssetPackSource | null) => {
    await act(async () => root.render(<Page source={source} />));
    await act(async () => void (await new Promise((done) => setTimeout(done, 5))));
  };
  await show(memoryPack({}).source);
  await show(memoryPack({}).source);
  expect(seen).toHaveLength(2);
  expect(seen[0]!.dispose).toHaveBeenCalledOnce();
  expect(seen[1]!.dispose).not.toHaveBeenCalled();
  await act(async () => root.unmount());
  expect(seen[1]!.dispose).toHaveBeenCalledOnce();
});
