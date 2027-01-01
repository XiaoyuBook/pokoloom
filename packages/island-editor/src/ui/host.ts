import type { AssetPackSource, Field, PlacementQuote } from "../core";
import { filesSource } from "../render/packLoader";

/** 编辑器自带的几个文件按钮怎么做事。取消时返回 null / false。 */
export interface EditorHost {
  openBlueprint(): Promise<string | null>;
  saveBlueprint(json: string): Promise<boolean>;
  openAssetPack(): Promise<AssetPackSource | null>;
  /** 现在用的岛（默认岛加上用户自己的数据）。提供后，新建时用它代替示意小岛。 */
  land?: Field | undefined;
}

/** 施工规划算出来的计划，或者它不肯算的原因。 */
export type PlacementAnswer = PlacementQuote | { readonly refused: string };

/**
 * 整栋落位要宿主做的事。取消时返回 null / false。
 * 没有 `check` 和 `quote` 的宿主（例如浏览器里的演示页）只能拖动、检查占地和导出，出不了施工计划。
 */
export interface PlacingHost {
  /** 选一张要整栋落位的蓝图。 */
  openBuilding(): Promise<string | null>;
  /** 让施工规划看看这张蓝图搭不搭得了。搭不了时返回原因。 */
  check?(blueprint: string): Promise<string | null>;
  /** 落位确认以后算施工计划。只做计算，不连任何设备。 */
  quote?(placement: string): Promise<PlacementAnswer>;
  savePlacement(json: string): Promise<boolean>;
}

function download(json: string, name: string): void {
  const url = URL.createObjectURL(new Blob([json], { type: "application/json" }));
  const link = document.createElement("a");
  link.href = url;
  link.download = name;
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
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
    download(json, "blueprint.json");
    return true;
  },
  async openAssetPack() {
    const files = await pickFiles((input) => (input.webkitdirectory = true));
    return files.length > 0 ? filesSource(files) : null;
  },
};

/** 浏览器里的整栋落位：用文件框选蓝图，落位存成下载的文件。没有施工规划可问。 */
export const browserPlacing: PlacingHost = {
  openBuilding: () => browserHost.openBlueprint(),
  async savePlacement(json) {
    download(json, "placement.json");
    return true;
  },
};
