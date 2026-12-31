// @vitest-environment jsdom
import { act } from "react";
import { type Root, createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { demoLayers } from "../demo/layers";
import {
  EditorSession,
  IslandEditor,
  browserHost,
  layIsland,
  readDefaultIsland,
  readIslandMap,
  readPersonalIsland,
  vec,
} from "../src";
import { sampleCatalog } from "./helpers";
import source from "../demo/data/sim-island-128.json?raw";


let container: HTMLElement;
let root: Root;
const mount = (session: EditorSession) => act(async () => root.render(<IslandEditor session={session} />));
const legend = () => container.querySelector('[aria-label="勘测状态"]');

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.spyOn(console, "error").mockImplementation(() => {});
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

describe("勘测状态的图例", () => {
  it("写明三种状态各有多少，每种有自己的图案色块", async () => {
    const session = EditorSession.field(sampleCatalog, readIslandMap(source));
    await mount(session);
    const text = legend()!.textContent!;
    expect(text).toContain("全岛");
    expect(text).toContain("看清 89%");
    expect(text).toContain("未知 9.8%");
    expect(text).toContain("矛盾 158 格");
    for (const kind of ["clear", "unknown", "conflict"]) {
      expect(legend()!.querySelector(`.pl-swatch-${kind}`)).not.toBeNull();
    }
    expect(container.textContent).toContain("带条纹的是未知，带叉的是矛盾");
  });

  it("“下一处矛盾”带到有矛盾格的地方，图例改成只算这附近", async () => {
    const session = EditorSession.field(sampleCatalog, readIslandMap(source));
    await mount(session);
    const next = [...legend()!.querySelectorAll("button")].find((b) => b.textContent === "下一处矛盾")!;
    await act(async () => next.click());
    const first = session.state.plot!;
    expect(first).not.toBeNull();
    expect(legend()!.textContent).toContain("这附近");
    expect(legend()!.textContent).toMatch(/矛盾 [1-9]\d* 格/);
    await act(async () => next.click());
    expect(session.state.plot).not.toBeNull();
  });

  it("不是扫描来的地形没有图例", async () => {
    await mount(EditorSession.empty(sampleCatalog, vec(6, 3, 6)));
    expect(legend()).toBeNull();
  });
});

describe("默认岛和用户数据叠在一起时", () => {
  const { preset, mine } = demoLayers(source);
  const base = readDefaultIsland(preset);
  const button = (name: string) =>
    [...container.querySelectorAll("button")].find((b) => b.textContent!.trim().startsWith(name));

  it("只有默认岛：说明没有核实过，不列改过和改动", async () => {
    await mount(EditorSession.field(sampleCatalog, layIsland(base, null)));
    const text = legend()!.textContent!;
    expect(text).toMatch(/默认 \d+%/);
    expect(text).toContain("扫描看清 0%");
    expect(text).not.toContain("改过");
    expect(legend()!.querySelector(".pl-swatch-preset")).not.toBeNull();
    expect(container.textContent).toContain("没有核实过你岛上是不是还这样");
    expect(button("下一处改动")).toBeUndefined();
  });

  it("有用户数据：列出改过的格数，“下一处改动”带到与默认不同的地块，状态栏写明来源", async () => {
    const island = layIsland(base, readPersonalIsland(mine));
    const session = EditorSession.field(sampleCatalog, island);
    await mount(session);
    expect(legend()!.textContent).toContain(`改过 ${island.count.edited} 格`);
    expect(legend()!.querySelector(".pl-swatch-edited")).not.toBeNull();
    await act(async () => button("下一处改动")!.click());
    const plot = session.state.plot!;
    const inside = island.changes.filter(
      (c) => c.x >= plot.x && c.x < plot.x + plot.width && c.z >= plot.z && c.z < plot.z + plot.depth,
    );
    expect(inside.length).toBeGreaterThan(0);
    const { x, z } = inside[0]!;
    await act(async () => session.hover(vec(x, island.terrain.standing(x, z), z)));
    expect(container.querySelector("footer")!.textContent).toMatch(/来源：本人.*，与默认不同/);
  });

  it("宿主给了现在用的岛时，新建默认在这座岛上，不再是示意小岛", async () => {
    HTMLDialogElement.prototype.showModal = function () {
      this.open = true;
    };
    const land = layIsland(base, readPersonalIsland(mine));
    const session = EditorSession.empty(sampleCatalog, vec(6, 3, 6));
    await act(async () => root.render(<IslandEditor session={session} host={{ ...browserHost, land }} />));
    await act(async () => button("新建")!.click());
    const dialog = container.querySelector("dialog")!;
    expect(dialog.textContent).toContain("默认岛（模拟）");
    expect(dialog.textContent).not.toContain("示意小岛");
    await act(async () => dialog.querySelector("form")!.requestSubmit());
    expect(session.state.plan.terrain).toBe(land.terrain);
    expect(session.state.site).not.toBeNull();
  });
});
