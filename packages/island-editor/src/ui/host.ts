import type { AssetPackSource } from "../core";
import { filesSource } from "../render/packLoader";

/** 编辑器自带的几个文件按钮怎么做事。取消时返回 null / false。 */
export interface EditorHost {
  openBlueprint(): Promise<string | null>;
  saveBlueprint(json: string): Promise<boolean>;
  openAssetPack(): Promise<AssetPackSource | null>;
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
