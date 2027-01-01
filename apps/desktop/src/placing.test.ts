import { invoke } from "@tauri-apps/api/core";
import { afterEach, describe, expect, it, vi } from "vitest";
import placed from "../../../examples/placement_house_on_test_site.json?raw";
import { desktopPlacing } from "./placing";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), isTauri: () => true }));
const backend = vi.mocked(invoke);
afterEach(() => backend.mockReset());

/** 后端对示例落位的答复，数值就是 `pokoloom-build fly-plan` 打印的（见 src-tauri/tests/island.rs）。 */
const PLANNED = {
  status: "planned",
  build: { steps: 49, blocks: 87, seconds: 60, energy: 13 },
  demolish: { steps: 121, blocks: 87, seconds: 154, energy: 52 },
  at: [0, 0],
  start: [0, -1],
};
const failure = { fileName: "落位.json", code: "file_write_denied", detail: "" };

describe("桌面软件里的整栋落位", () => {
  it("施工计划原样交给编辑器，一个数都不改", async () => {
    backend.mockResolvedValue(PLANNED);
    await expect(desktopPlacing.quote!(placed)).resolves.toEqual({ build: PLANNED.build, demolish: PLANNED.demolish });
    expect(backend).toHaveBeenCalledExactlyOnceWith("plan_placement", { placement: placed });
  });

  it("后端不肯算时把它的原因交给编辑器", async () => {
    backend.mockResolvedValue({ status: "refused", reason: "建筑放不下：场地 (7,0) 有栅栏" });
    await expect(desktopPlacing.quote!(placed)).resolves.toEqual({ refused: "建筑放不下：场地 (7,0) 有栅栏" });
    backend.mockResolvedValue({ status: "failed", failure: { fileName: "my-island.json", code: "my_island_invalid", detail: "第 1 行" } });
    await expect(desktopPlacing.quote!(placed)).rejects.toThrow(/第 1 行/);
    // 认不出的答复不当成能搭。
    backend.mockResolvedValue({ status: "将来才有的状态" });
    await expect(desktopPlacing.quote!(placed)).rejects.toThrow(/看不懂/);
  });

  it("选蓝图：取消不算错；施工规划搭不了的说出原因", async () => {
    // 初始位置是后端的施工规划选的，原样交给编辑器。
    backend.mockResolvedValue({ status: "picked", blueprint: "{}", at: { east: -11, south: 45 }, search: "found" });
    await expect(desktopPlacing.openBuilding()).resolves.toEqual({
      source: "{}",
      at: { east: -11, south: 45 },
      hint: null,
    });
    // 没选到时说明原因。
    backend.mockResolvedValue({ status: "picked", blueprint: "{}", at: null, search: "nowhere" });
    await expect(desktopPlacing.openBuilding()).resolves.toMatchObject({ at: null, hint: expect.stringMatching(/没有找到放得下/) });
    backend.mockResolvedValue({ status: "picked", blueprint: "{}", at: null, search: "gave_up" });
    await expect(desktopPlacing.openBuilding()).resolves.toMatchObject({ at: null, hint: expect.stringMatching(/没有代选位置/) });
    expect(backend).toHaveBeenLastCalledWith("open_building");
    backend.mockResolvedValue({ status: "cancelled" });
    await expect(desktopPlacing.openBuilding()).resolves.toBeNull();
    backend.mockResolvedValue({ status: "refused", reason: "蓝图超出施工预算" });
    await expect(desktopPlacing.openBuilding()).rejects.toThrow("蓝图超出施工预算");
    backend.mockResolvedValue({ status: "failed", failure: { ...failure, code: "input_not_released" } });
    await expect(desktopPlacing.openBuilding()).rejects.toThrow();
  });

  it("导出落位：存了、取消了、没存成", async () => {
    backend.mockResolvedValue({ status: "saved" });
    await expect(desktopPlacing.savePlacement(placed)).resolves.toBe(true);
    expect(backend).toHaveBeenCalledExactlyOnceWith("save_placement", { placement: placed });
    backend.mockResolvedValue({ status: "cancelled" });
    await expect(desktopPlacing.savePlacement(placed)).resolves.toBe(false);
    backend.mockResolvedValue({ status: "failed", failure });
    await expect(desktopPlacing.savePlacement(placed)).rejects.toThrow(/没有写入权限/);
  });
});
