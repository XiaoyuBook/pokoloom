// @vitest-environment jsdom
import { act } from "react";
import { type Root, createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  type AssetPackSource,
  type CatalogJson,
  EditorSession,
  ICON_LIMITS,
  IslandEditor,
  PACK_MANIFEST,
  readCatalog,
  vec,
} from "../src";
import { Palette } from "../src/ui/Palette";
import { ICON_MANIFEST, cubeIcon, memoryPack, png } from "./icons";

const makeLimitPlaceable = (id: string, width: number, height: number, depth: number) => ({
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

const limitCatalogJson: CatalogJson = {
  schema_version: "1.0.0",
  catalog_id: "palette-limits",
  catalog_version: "1",
  coordinate_system: { rotation_axis: "y_cw" },
  placeables: [
    makeLimitPlaceable("legal-40", 40, 4, 40),
    makeLimitPlaceable("too-wide", 50_000, 1, 1),
    makeLimitPlaceable("too-many-cells", 1024, 1, 1024),
  ],
};

describe("Palette 限制与缩略图", () => {
  let limitRoot: Root;
  let limitContainer: HTMLElement;

  afterEach(() => {
    act(() => {
      limitRoot?.unmount();
    });
    limitContainer?.remove();
  });

  it("用真实 DOM 禁用所有旋转都超限的物件，保留合法的大物件", async () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const session = EditorSession.empty(readCatalog(limitCatalogJson), vec(2, 1, 2));
    limitContainer = document.body.appendChild(document.createElement("div"));
    limitRoot = createRoot(limitContainer);
    await act(async () =>
      limitRoot.render(<Palette session={session} icons={null} view={null} onChoose={vi.fn()} />),
    );

    const item = (id: string) =>
      [...limitContainer.querySelectorAll<HTMLButtonElement>("button.pl-item")].find(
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

const COUNT = 1800;
const dims = { width: 1, height: 1, depth: 1 };
/** 名称每 100 个重复一次，只能靠编号和图标区分。 */
const catalog = readCatalog({
  schema_version: "1.0.0",
  catalog_id: "many",
  catalog_version: "1",
  coordinate_system: { rotation_axis: "y_cw" },
  placeables: Array.from({ length: COUNT }, (_, i) => ({
    id: String(i + 1),
    asset_key: `test:item/${i + 1}`,
    names: { zh: `第${i % 100}号奖杯` },
    category: i % 3 === 0 ? "方块" : i % 3 === 1 ? "家具" : null,
    disambiguation: null,
    dimensions: dims,
    rotation: {
      allowed_rotations: null,
      bounds_by_deg: { 0: dims, 90: dims, 180: dims, 270: dims },
    },
    paint_parts: [],
    pattern_parts: [],
  })),
} satisfies CatalogJson);

const GOOD = png(4, 4, cubeIcon(4, [90, 120, 60]));
let session: EditorSession;
let container: HTMLElement;
let root: Root;
const live = new Set<string>();
const outside = vi.fn();

const render = (assetPack: AssetPackSource | null) =>
  act(async () =>
    root.render(
      <div onKeyDown={outside}>
        <IslandEditor session={session} assetPack={assetPack} />
      </div>,
    ),
  );
const flush = () => act(async () => void (await new Promise((done) => setTimeout(done, 5))));
const list = () => container.querySelector<HTMLElement>(".pl-palette-list")!;
const rows = () => [...list().querySelectorAll<HTMLButtonElement>("button")];
const images = () => [...list().querySelectorAll("img")];
const scroll = (top: number) =>
  act(async () => {
    list().scrollTop = top;
    list().dispatchEvent(new Event("scroll"));
  });
async function change(field: "input" | "select", value: string) {
  const el = container.querySelector<HTMLInputElement>(`.pl-palette ${field}`)!;
  await act(async () => {
    const type = field === "input" ? HTMLInputElement : HTMLSelectElement;
    Object.getOwnPropertyDescriptor(type.prototype, "value")!.set!.call(el, value);
    el.dispatchEvent(new Event(field === "input" ? "input" : "change", { bubbles: true }));
  });
}

describe("物件列表与图标", () => {
  beforeEach(async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    // jsdom 没有 WebGL。
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
    vi.spyOn(console, "error").mockImplementation(() => {});
    HTMLElement.prototype.scrollTo ??= () => {};
    live.clear();
    outside.mockClear();
    let next = 0;
    URL.createObjectURL = () => {
      const url = `blob:test/${next++}`;
      live.add(url);
      return url;
    };
    URL.revokeObjectURL = (url) => void live.delete(url);
    session = EditorSession.empty(catalog, vec(6, 3, 6));
    container = document.body.appendChild(document.createElement("div"));
    root = createRoot(container);
    await render(null);
  });
  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    expect(live.size).toBe(0);
    vi.restoreAllMocks();
  });

  describe("物件列表", () => {
    it("上千种物件只渲染看得见的部分，滚到哪里显示哪里", async () => {
      expect(rows().length).toBeLessThan(40);
      expect(container.querySelector(".pl-palette")!.textContent).toContain("1,800 种物件");
      await scroll(46 * 900);
      expect(rows().length).toBeLessThan(40);
      const shown = rows().map((row) => Number(row.dataset.row));
      expect(shown).toContain(900);
      // 第一行保留着键盘位置。
      expect(shown[0]).toBe(0);
      await scroll(46 * COUNT);
      expect(rows().at(-1)!.dataset.row).toBe(String(COUNT - 1));
    });

    it("重名物件显示不同的编号，可按编号和分类查找", async () => {
      await change("input", "第7号奖杯");
      const same = rows().filter((row) => row.title === "第7号奖杯");
      expect(same.length).toBeGreaterThan(5);
      expect(
        new Set(same.map((row) => row.querySelector(".pl-item-info")!.textContent)).size,
      ).toBe(same.length);
      await change("input", "1708 方块");
      expect(rows().map((row) => row.title)).toEqual(["第7号奖杯"]);
      await act(async () => rows()[0]!.click());
      expect(session.state.placeableId).toBe("1708");
    });

    it("按分类筛选并回到开头", async () => {
      await scroll(46 * 1500);
      await change("select", "未分类");
      expect(list().scrollTop).toBe(0);
      expect(container.querySelector(".pl-palette")!.textContent).toContain("600 种物件");
      expect(rows().every((row) => row.textContent!.includes("未分类"))).toBe(true);
      await change("input", "没有这种东西");
      expect(rows()).toHaveLength(0);
      expect(container.querySelector(".pl-palette")!.textContent).toContain("没有找到");
    });

    it("方向键移动焦点，Home 和 End 到两端，不触发画面的快捷键", async () => {
      const press = (key: string) =>
        act(async () => {
          const init = { key, bubbles: true, cancelable: true };
          document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", init));
        });
      await act(async () => rows()[0]!.focus());
      await press("ArrowDown");
      expect((document.activeElement as HTMLElement).dataset.row).toBe("1");
      await press("End");
      expect((document.activeElement as HTMLElement).dataset.row).toBe(String(COUNT - 1));
      expect(rows().filter((row) => row.tabIndex === 0)).toHaveLength(1);
      // 焦点所在的行滚出画面后仍在。
      await scroll(0);
      expect((document.activeElement as HTMLElement).dataset.row).toBe(String(COUNT - 1));
      await press("Home");
      expect((document.activeElement as HTMLElement).dataset.row).toBe("0");
      expect(outside).not.toHaveBeenCalled();
    });
  });

  describe("物件图标", () => {
    const icon = (id: number) => `icons/item_${String(id).padStart(4, "0")}.png`;
    const all = Object.fromEntries(Array.from({ length: COUNT }, (_, i) => [icon(i + 1), GOOD]));

    it("只读取看得见的图标，滚动后读取新的", async () => {
      const { source, reads } = memoryPack(all);
      await render(source);
      await flush();
      expect(images().length).toBe(rows().length);
      expect(reads.length).toBeLessThan(40);
      await scroll(46 * 1000);
      await flush();
      expect(images().length).toBe(rows().length);
      expect(reads.length).toBeLessThan(80);
      expect(live.size).toBeLessThanOrEqual(ICON_LIMITS.idle + 40);
    });

    it("没有图标的物件显示占地图，解不开的图也换成占地图", async () => {
      const { source } = memoryPack({ [icon(1)]: GOOD, [icon(4)]: "坏图" });
      await render(source);
      await flush();
      expect(images()).toHaveLength(1);
      expect(list().querySelectorAll('[title^="图标不能用"]')).toHaveLength(1);
      expect(list().querySelectorAll(".pl-footprint")).toHaveLength(rows().length - 1);
      await act(async () => void images()[0]!.dispatchEvent(new Event("error")));
      expect(images()).toHaveLength(0);
    });

    it("换素材包后不残留旧图标，旧地址全部释放", async () => {
      await render(memoryPack(all).source);
      await flush();
      const old = new Set(images().map((img) => img.src));
      expect(old.size).toBeGreaterThan(10);
      const next = memoryPack({ [icon(1)]: GOOD });
      await render(next.source);
      expect(images().filter((img) => old.has(img.src))).toEqual([]);
      await flush();
      expect(images()).toHaveLength(1);
      expect(live.size).toBe(1);
      // 换成贴图包或停用时同样如此。
      const looks = {
        format: "pokoloom-asset-pack",
        format_version: "0.1",
        name: "贴图",
        assets: {},
      };
      await render(memoryPack({}, looks).source);
      await flush();
      expect(images()).toHaveLength(0);
      expect(live.size).toBe(0);
    });

    it("换得很快时，先选的素材包晚读完也不会盖住后选的", async () => {
      let finish = (_: Blob) => {};
      const slow: AssetPackSource = {
        read: (path) =>
          path === PACK_MANIFEST
            ? new Promise((done) => (finish = done))
            : Promise.resolve(new Blob([GOOD])),
      };
      await render(slow);
      await render(memoryPack({}).source);
      await flush();
      await act(async () => finish(new Blob([JSON.stringify(ICON_MANIFEST)])));
      await flush();
      expect(images()).toHaveLength(0);
      expect(live.size).toBe(0);
    });
  });
});
