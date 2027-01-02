/** 前端调用桌面后端的唯一入口。实验性接口，见 `types.ts`。 */
import { invoke, isTauri } from "@tauri-apps/api/core";
import type {
  BuildingOutcome,
  FileKind,
  IslandOutcome,
  OpenOutcome,
  PlacementSaved,
  PlanOutcome,
  Restored,
  SaveOutcome,
  Snapshot,
} from "./types";

export type * from "./types";
export { DEVICES, DeviceController, beginModalRest, endModalRest } from "./controller";
export { PadController, PadOverlay, savedSize } from "./pad";
export type { PadPanelState } from "./pad";
export { CaptureController, isCapturing } from "./capture";
export type { CaptureFrame, CaptureState } from "./capture";
export type { DeviceChoice, DeviceState, DeviceView } from "./controller";

/** 在普通浏览器中打开时为 false，此时不能调用下面的命令。 */
export const hasBackend = (): boolean => isTauri();

/** 恢复上次的素材目录、蓝图和素材包。每次运行只会真正读取一次，刷新界面后得到同样的结果。 */
export const restoreRecent = (): Promise<Restored> => invoke("restore_recent");

export const getSnapshot = (): Promise<Snapshot> => invoke("get_snapshot");

/** 弹出系统对话框选文件，读取和校验都在 Rust 端完成。 */
export const openFile = (kind: FileKind): Promise<OpenOutcome> =>
  invoke(kind === "catalog" ? "open_catalog" : "open_blueprint");

/** 关闭当前蓝图，开始一份还没有文件的新规划。 */
export const closeBlueprint = (): Promise<Snapshot> => invoke("close_blueprint");

/** 由 Rust 端校验、选位置并写入。成功后，写入的文件就是当前蓝图。 */
export const saveBlueprint = (text: string): Promise<SaveOutcome> => invoke("save_blueprint", { text });

/** 用户自己的岛数据，盖在默认岛上面。 */
export const readMyIsland = (): Promise<IslandOutcome> => invoke("read_my_island");

/** 选一份扫描结果并进用户自己的岛数据。 */
export const addIslandScan = (): Promise<IslandOutcome> => invoke("add_island_scan");

/** 清空用户自己的岛数据，回到默认岛。原来的文件在本机改名留底。 */
export const clearMyIsland = (): Promise<IslandOutcome> => invoke("clear_my_island");

/** 选一张要整栋落位的蓝图。施工规划先看过，搭不了的不给。不动当前打开的规划。 */
export const openBuilding = (): Promise<BuildingOutcome> => invoke("open_building");

/** 落位放好以后的施工计划。后端只读本机的岛数据并做计算，不连任何设备。 */
export const planPlacement = (placement: string): Promise<PlanOutcome> => invoke("plan_placement", { placement });

/** 把确认过的落位存成文件。 */
export const savePlacement = (placement: string): Promise<PlacementSaved> => invoke("save_placement", { placement });

/** 页面加载或刷新后向后端申请新的关闭保护会话编号。 */
export const beginCloseSession = (): Promise<number> => invoke("begin_close_session");

/** 告诉后端有没有未保存的改动，关闭窗口时据此提示。 */
export const setUnsaved = (epoch: number, revision: number, unsaved: boolean): Promise<void> =>
  invoke("set_unsaved", { epoch, revision, unsaved });
export const markUnsavedSyncUnknown = (epoch: number): Promise<void> =>
  invoke("mark_unsaved_sync_unknown", { epoch });
export const confirmCloseState = (
  token: number,
  epoch: number,
  revision: number,
  unsaved: boolean,
): Promise<void> => invoke("confirm_close_state", { token, epoch, revision, unsaved });

/** 选择素材包文件夹。返回读取时要用的编号，取消时为 null。核对过清单后要调用 `keepAssetPack`。 */
export const openAssetPack = (): Promise<number | null> => invoke("open_asset_pack");

/** 换上刚选的素材包，下次启动时恢复。在此之前原来的继续使用。 */
export const keepAssetPack = (pack: number): Promise<void> => invoke("keep_asset_pack", { pack });

/** 停用素材包，下次启动也不再读取。 */
export const closeAssetPack = (): Promise<void> => invoke("close_asset_pack");

/** 读取包内文件。失败时以错误码拒绝。可传 `maxBytes` 收紧单文件体积上限。 */
export const readAssetPackFile = (pack: number, path: string, maxBytes?: number): Promise<ArrayBuffer> =>
  invoke("read_asset_pack_file", maxBytes === undefined ? { pack, path } : { pack, path, maxBytes });
