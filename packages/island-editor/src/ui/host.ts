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
 * 选好的一张蓝图。`at` 是施工规划给它选的初始位置（占地最西、最北一格）。
 * 宿主让施工规划找过、但没有找到或放弃了，给 `null`：编辑器不再自己找，建筑停在眼前。
 * 宿主没有代选位置这回事（例如浏览器里的演示页）就不给这一项：编辑器自己在工作量上限以内找。
 */
export interface PickedBuilding {
  readonly source: string;
  readonly at?: { readonly east: number; readonly south: number } | null;
  /** 要告诉用户的话，例如为什么没有代选位置。 */
  readonly hint?: string | null;
}

/**
 * 整栋落位要宿主做的事。取消时返回 null / false。
 *
 * “这里可以放”以 `quote` 的答复为准：建筑每停到一处占地没问题的地方，编辑器就拿那里的落位来问，
 * 答复是计划才算可以放、才能确认和导出。没有 `quote` 的宿主（例如浏览器里的演示页）只能拖动
 * 和看占地检查，确认不了，也导不出落位。
 */
export interface PlacingHost {
  /** 选一张要整栋落位的蓝图。 */
  openBuilding(): Promise<PickedBuilding | null>;
  /** 让施工规划看看这张蓝图搭不搭得了。搭不了时返回原因。 */
  check?(blueprint: string): Promise<string | null>;
  /**
   * 让施工规划算这个落位的计划；放不下、够不到时返回 `{ refused }` 给出原因。只做计算，不连任何设备。
   * 没能问到（读不到岛数据、后端出错）时抛出，界面会与“规划说搭不了”分开写。
   */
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

/** 浏览器里的整栋落位：用文件框选蓝图。没有施工规划可问，所以只能拖动和看占地检查，确认不了。 */
export const browserPlacing: PlacingHost = {
  async openBuilding() {
    const source = await browserHost.openBlueprint();
    return source === null ? null : { source };
  },
  async savePlacement(json) {
    download(json, "placement.json");
    return true;
  },
};
