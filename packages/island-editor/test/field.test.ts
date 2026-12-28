import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { EditorSession, FieldError, SURFACE, readField, vec } from "../src/core";
import { sampleCatalog } from "./helpers";

const source = readFileSync(new URL("../../../examples/field_test_site.json", import.meta.url), "utf8");
const field = readField(source);
const at = (x: number, z: number) => field.toEditor(x, z);
const change = (edit: (json: Record<string, any>) => void) => {
  const json = JSON.parse(source);
  edit(json);
  return () => readField(JSON.stringify(json));
};

describe("实地量出来的地", () => {
  it("左右不变、前后相反，近处的 z 更大", () => {
    const [near, far] = [at(2, -3), at(2, 11)];
    expect(near.x).toBe(far.x);
    expect(near.z).toBeGreaterThan(far.z);
    expect(at(3, 0).x).toBe(at(2, 0).x + 1);
  });

  it("泥路、草地和高低差落在量到的格子上", () => {
    const { terrain } = field;
    const surface = (x: number, z: number) => terrain.surface[at(x, z).z * terrain.width + at(x, z).x];
    const height = (x: number, z: number) => terrain.height(at(x, z).x, at(x, z).z);
    // 泥路在 z=3 起多出右边一列，z=8 起少掉左边一列。
    expect([3, 4, 5].map((x) => surface(x, 2) === SURFACE.path)).toEqual([true, true, false]);
    expect([3, 4, 5].map((x) => surface(x, 5) === SURFACE.path)).toEqual([true, true, true]);
    expect([3, 4, 5].map((x) => surface(x, 9) === SURFACE.path)).toEqual([false, true, true]);
    expect([height(0, 0), height(9, 9), height(11, 9)]).toEqual([4, 5, 3]);
  });

  it("5×5×5 房子的地方是空的，压到栅栏会报重叠", () => {
    const session = EditorSession.field(sampleCatalog, field);
    const { plan } = session.state;
    const put = (x: number, z: number) =>
      plan.commit([], [{ placeableId: "blk_brick", at: vec(at(x, z).x, 4, at(x, z).z), rotation: 0 }]);
    for (let x = 0; x < 5; x++) for (let z = 0; z < 5; z++) expect(put(x, z).problems).toEqual([]);
    expect(put(8, 3).problems[0]?.code).toBe("terrain");
  });

  it("没看清的格子和占用物上方都是未知，不当成空地", () => {
    const site = EditorSession.field(sampleCatalog, field).state.site!;
    const state = (x: number, y: number, z: number) => site.at(vec(at(x, z).x, y, at(x, z).z));
    expect(state(0, 4, 0)).toBe("empty");
    expect(state(0, 8, 0)).toBe("empty");
    expect(state(0, 9, 0)).toBe("unknown");
    expect(state(-5, 4, 0)).toBe("unknown");
    expect(state(8, 5, 3)).toBe("unknown");
  });

  it("拒绝残缺或自相矛盾的文件", () => {
    for (const edit of [
      (j) => void (j.height[0] += "4"),
      (j) => void (j.height[1] = j.height[1].replace("4", "x")),
      (j) => void (j.surface[0] = "g".repeat(j.surface[0].length)),
      (j) => void j.obstacles.push({ name: "外面", x: 40, z: 0, width: 1, depth: 1 }),
      (j) => void j.obstacles.push({ name: "没量过的地方", x: -5, z: 0, width: 1, depth: 1 }),
      (j) => void (j.format_version = "9"),
      (j) => void delete j.obstacles,
    ] as ((j: Record<string, any>) => void)[]) {
      expect(change(edit)).toThrow(FieldError);
    }
  });
});
