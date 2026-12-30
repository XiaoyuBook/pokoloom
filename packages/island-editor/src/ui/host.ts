import type { AssetPackSource, Field, Plan } from "../core";
import { filesSource } from "../render/packLoader";

/**
 * 文件操作由宿主提供；桌面软件可换成系统对话框。取消时返回 null / false。
 * 宿主自己更换会话或素材包时也返回 null，组件不再重复处理。
 */
export interface EditorHost {
  openBlueprint(): Promise<string | null>;
  saveBlueprint(json: string): Promise<boolean>;
  openAssetPack(): Promise<AssetPackSource | null>;
  /** 现在用的岛（默认岛加上用户自己的数据）。提供后，新建时用它代替示意小岛。 */
  land?: Field | undefined;
  /** 提供后，新建的规划交给宿主处理；否则在当前会话里替换，可以撤销。 */
  newPlan?(plan: Plan): Promise<void>;
  /**
   * 弹出模态对话框之前调用，抛出异常则不弹出。对话框会挡住宿主的其他按钮，例如急停。
   * 若返回清理函数，则在对话框关闭或组件卸载时调用以解除后端封锁。
   */
  beforeModal?(): Promise<(() => void) | void>;
}

function pickFiles(setup: (input: HTMLInputElement) => void): Promise<File[]> {
  return new Promise((resolve) => {
    const input = document.createElement("input");
    input.type = "file";
    setup(input);
    input.addEventListener("change", () => resolve([...(input.files ?? [])]));
    input.addEventListener("cancel", () => resolve([]));
    input.click();
  });
}

export const browserHost: EditorHost = {
  async openBlueprint() {
    const [file] = await pickFiles((input) => (input.accept = ".json,application/json"));
    return file ? file.text() : null;
  },
  async saveBlueprint(json) {
    const url = URL.createObjectURL(new Blob([json], { type: "application/json" }));
    const link = document.createElement("a");
    link.href = url;
    link.download = "blueprint.json";
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 10_000);
    return true;
  },
  async openAssetPack() {
    const files = await pickFiles((input) => (input.webkitdirectory = true));
    return files.length > 0 ? filesSource(files) : null;
  },
};
