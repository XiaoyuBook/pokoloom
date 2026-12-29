import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import groundFile from "../../../examples/blueprint_m1_ground_10x10.json";
import furnitureFile from "../../../examples/blueprint_rotating_furniture.json";
import catalogFile from "../../../tools/catalog/samples/catalog.sample.json";
import type { Restored, Snapshot } from "./api";
import furniture from "./api/fixtures/furniture.json";
import unchecked from "./api/fixtures/unchecked.json";
import { useWorkspace } from "./useWorkspace";

const view = (workspace: unknown, catalog: unknown, blueprint: unknown) =>
  ({ workspace, editor: { catalog, blueprint } }) as Snapshot;
const EMPTY = view({ catalog: null, blueprint: null }, null, null);
const CATALOG = view({ ...furniture, blueprint: null }, catalogFile, null);
const PLAN = view(furniture, catalogFile, furnitureFile);
/** 蓝图还在，目录不在了。 */
const ORPHAN = view(unchecked, null, groundFile);

/** 后端的内容由测试改，恢复的结果由测试决定什么时候到。 */
function begin() {
  const backend = { now: EMPTY, snapshots: 0 };
  let finish = (_: Restored) => {};
  mockIPC(
    (command) => {
      if (command === "get_snapshot") return (backend.snapshots++, backend.now);
      if (command === "restore_recent") return new Promise((done) => (finish = done));
      if (command === "close_blueprint") return (backend.now = CATALOG);
      if (command === "open_catalog") return { status: "opened", snapshot: (backend.now = CATALOG) };
      return command === "begin_close_session" ? 1 : undefined;
    },
    { shouldMockEvents: true },
  );
  const { result } = renderHook(() => useWorkspace());
  const restored = async (patch: Partial<Restored>) => {
    await waitFor(() => expect(result.current.busy).toBeNull());
    await act(async () => finish({ catalog: false, blueprint: false, pack: null, problems: [], ...patch }));
    await waitFor(() => expect(result.current.restoring).toBe(false));
  };
  const ready = () => waitFor(() => expect(result.current.busy).toBeNull());
  return { backend, files: () => result.current, restored, ready };
}

beforeEach(() => vi.stubGlobal("isTauri", true));
afterEach(() => {
  cleanup();
  clearMocks();
  vi.unstubAllGlobals();
});

it("启动后显示上次的蓝图", async () => {
  const { backend, files, restored } = begin();
  await waitFor(() => expect(files().busy).toBeNull());
  backend.now = PLAN;
  await restored({ catalog: true, blueprint: true });
  expect(files().workspace.blueprint?.fileName).toBe(furniture.blueprint.fileName);
  expect(files().session?.state.plan.pieces.size).toBeGreaterThan(0);
  expect(files().unsaved).toBe(false);
});

it("目录不在时仍显示蓝图，并说明缺了什么", async () => {
  const { backend, files, restored, ready } = begin();
  await ready();
  backend.now = ORPHAN;
  const failure = { fileName: "目录.json", code: "file_not_found", detail: "" };
  await restored({ blueprint: true, problems: [{ kind: "catalog", failure }] });
  expect(files().workspace.blueprint?.fileName).toBe(unchecked.blueprint.fileName);
  expect(files().notices.catalog).toEqual({ type: "failed", failure });
});

it("上次的蓝图不在时说明原因，目录照常可用", async () => {
  const { backend, files, restored, ready } = begin();
  await ready();
  backend.now = CATALOG;
  const failure = { fileName: "我的岛.json", code: "file_not_found", detail: "" };
  await restored({ catalog: true, problems: [{ kind: "blueprint", failure }] });
  expect(files().notices.blueprint).toEqual({ type: "failed", failure });
  expect(files().session).not.toBeNull();
});

/** 后端已经换上蓝图，但结果还没传到界面时，用户又做了别的事。 */
it("晚到的结果不会重置用户刚开始的规划", async () => {
  const { backend, files, restored, ready } = begin();
  await ready();
  await act(async () => void (await files().open("catalog")));
  await act(async () => void (await files().newPlan()));
  const { session } = files();
  expect(session).not.toBeNull();
  await restored({ catalog: true, blueprint: true });
  expect(files().session).toBe(session);
  expect(files().workspace.blueprint).toBeNull();

  // 就算后端真的还留着一份，也不能盖掉没保存的改动。
  expect(backend.now).toBe(CATALOG);
});

it("晚到的蓝图不会盖掉没保存的改动", async () => {
  const { backend, files, restored, ready } = begin();
  await ready();
  await act(async () => void (await files().open("catalog")));
  const { session } = files();
  act(() => {
    session!.enterPlot(98, 86);
    session!.nudge({ x: 0, y: 0, z: 0 });
    session!.apply();
  });
  expect(files().unsaved).toBe(true);
  backend.now = PLAN;
  await restored({ catalog: true, blueprint: true });
  expect(files().session).toBe(session);
  expect(files().unsaved).toBe(true);
});
