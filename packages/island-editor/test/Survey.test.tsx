// @vitest-environment jsdom
import { act } from "react";
import { type Root, createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { EditorSession, IslandEditor, readIslandMap, vec } from "../src";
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

  it("“下一处矛盾”带到有矛盾格的地块，图例改成只算这一块", async () => {
    const session = EditorSession.field(sampleCatalog, readIslandMap(source));
    await mount(session);
    const next = [...legend()!.querySelectorAll("button")].find((b) => b.textContent === "下一处矛盾")!;
    await act(async () => next.click());
    const first = session.state.plot!;
    expect(first).not.toBeNull();
    expect(legend()!.textContent).toContain("这块地");
    expect(legend()!.textContent).toMatch(/矛盾 [1-9]\d* 格/);
    await act(async () => next.click());
    expect(session.state.plot).not.toBeNull();
  });

  it("不是扫描来的地形没有图例", async () => {
    await mount(EditorSession.empty(sampleCatalog, vec(6, 3, 6)));
    expect(legend()).toBeNull();
  });
});
