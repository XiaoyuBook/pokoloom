import { ComingSoon } from "../components/ComingSoon";

export function BuildPage() {
  return (
    <ComingSoon
      title="逐格施工"
      plans={[
        "选一份校验通过的蓝图，确认材料和位置后开始施工",
        "每放一格都用采集画面核对，结果写回沙盘",
        "画面中断、设备断开或目标不明时自动停下，确认安全后再继续",
        "首个版本只摆放方块，不会拆除已有的方块",
      ]}
    />
  );
}
