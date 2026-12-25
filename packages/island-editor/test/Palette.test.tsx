// @vitest-environment jsdom
import { act } from "react";
import { type Root, createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { type CatalogJson, EditorSession, readCatalog, vec } from "../src/core";
import { Palette } from "../src/ui/Palette";

const placeable = (id: string, width: number, height: number, depth: number) => ({
  id,
  asset_key: `test:${id}`,
  names: { zh: id },
  category: "测试",
  disambiguation: null,
  dimensions: { width, height, depth },
  rotation: {
    allowed_rotations: [0, 90, 180, 270],
    bounds_by_deg: {
      0: { width, height, depth },
      90: { width: depth, height, depth: width },
      180: { width, height, depth },
      270: { width: depth, height, depth: width },
    },
  },
  paint_parts: [],
  pattern_parts: [],
});

const catalogJson: CatalogJson = {
  schema_version: "1.0.0",
  catalog_id: "palette-limits",
  catalog_version: "1",
  coordinate_system: { rotation_axis: "y_cw" },
  placeables: [
    placeable("legal-40", 40, 4, 40),
    placeable("too-wide", 50_000, 1, 1),
    placeable("too-many-cells", 1024, 1, 1024),
  ],
};

let root: Root;
let container: HTMLElement;

afterEach(() => {
  act(() => {
    root?.unmount();
  });
  container?.remove();
});

describe("Palette 限制与缩略图", () => {
  it("用真实 DOM 禁用所有旋转都超限的物件，保留合法的大物件", async () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const session = EditorSession.empty(
      readCatalog(catalogJson),
      vec(2, 1, 2),
    );
    container = document.body.appendChild(document.createElement("div"));
    root = createRoot(container);
    await act(async () => root.render(<Palette session={session} onChoose={vi.fn()} />));

    const item = (id: string) =>
      [...container.querySelectorAll<HTMLButtonElement>("button.pl-item")].find(
        (button) => button.querySelector(".pl-item-name")?.textContent === id,
      )!;
    const legal = item("legal-40");
    const tooWide = item("too-wide");
    const tooMany = item("too-many-cells");

    expect(legal.disabled).toBe(false);
    expect(legal.dataset.unplaceable).toBeUndefined();
    expect(tooWide.disabled).toBe(true);
    expect(tooMany.disabled).toBe(true);
    expect(tooWide.dataset.unplaceable).toBe("true");
    expect(tooMany.textContent).toContain("不能放置");
    for (const button of [legal, tooWide, tooMany]) {
      const svg = button.querySelector("svg")!;
      const rect = svg.querySelector("rect")!;
      expect(svg.querySelector(".pl-footprint-grid")?.getAttribute("d")).toBe("");
      expect(Number(rect.getAttribute("width"))).toBeGreaterThanOrEqual(2);
      expect(Number(rect.getAttribute("height"))).toBeGreaterThanOrEqual(2);
    }
  });
});
