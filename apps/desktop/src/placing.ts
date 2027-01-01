import type { PlacingHost } from "@pokoloom/island-editor";
import { type Failure, openBuilding, planPlacement, savePlacement } from "./api";
import { issueMessage } from "./messages";

/** 后端没办成的事，写成一句话交给编辑器显示。 */
function failed({ code, detail }: Failure): Error {
  const { title, fix } = issueMessage(code);
  return new Error(detail ? `${title}：${detail}。${fix}` : `${title}。${fix}`);
}

const HINTS = {
  found: null,
  nowhere: "自己的岛数据里没有找到放得下这栋建筑的地方，先放在眼前，请自己拖着找。",
  gave_up: "这栋建筑较大或能放的地方不好找，没有代选位置，请自己拖到想放的地方，停下后会核对能不能搭。",
} as const;

/**
 * 整栋落位在桌面软件里怎么做：蓝图由后端读取并交给施工规划过目、选好初始位置；建筑每停到一处，
 * 由后端换算并估算施工计划，算得出来才算可以放。
 * 后端只读文件、只做计算，不发送任何设备输入。
 */
export const desktopPlacing: PlacingHost = {
  async openBuilding() {
    const outcome = await openBuilding();
    if (outcome.status === "cancelled") return null;
    if (outcome.status === "refused") throw new Error(outcome.reason);
    if (outcome.status === "failed") throw failed(outcome.failure);
    // 初始位置由施工规划选，它给的地方一定算得出计划。没选到时说明原因，由用户自己拖。
    return { source: outcome.blueprint, at: outcome.at, hint: HINTS[outcome.search] };
  },
  async quote(placement) {
    const outcome = await planPlacement(placement);
    if (outcome.status === "refused") return { refused: outcome.reason };
    if (outcome.status === "failed") throw failed(outcome.failure);
    // 只有明说算出来了才是计划；认不出的答复不当成能搭。
    if (outcome.status !== "planned") throw new Error("施工规划的答复看不懂");
    return { build: outcome.build, demolish: outcome.demolish };
  },
  async savePlacement(placement) {
    const outcome = await savePlacement(placement);
    if (outcome.status === "failed") throw failed(outcome.failure);
    return outcome.status === "saved";
  },
};
