/** 前端调用桌面后端的唯一入口。实验性接口，见 `types.ts`。 */
import { invoke, isTauri } from "@tauri-apps/api/core";
import type { FileKind, OpenOutcome, Workspace } from "./types";

export type * from "./types";

/** 在普通浏览器中打开时为 false，此时不能调用下面的命令。 */
export const hasBackend = (): boolean => isTauri();

export const getWorkspace = (): Promise<Workspace> => invoke("get_workspace");

/** 弹出系统对话框选文件，读取和校验都在 Rust 端完成。 */
export const openFile = (kind: FileKind): Promise<OpenOutcome> =>
  invoke(kind === "catalog" ? "open_catalog" : "open_blueprint");
