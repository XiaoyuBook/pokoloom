import { IslandEditor, ViewButton } from "@pokoloom/island-editor";
import type { IslandEditorProps } from "@pokoloom/island-editor";
import { desktopPlacing } from "../placing";
import type { Theme, ThemeChoice } from "../theme";

interface Props extends Omit<IslandEditorProps, "host" | "night" | "extras" | "placing"> {
  theme: Theme;
}

/**
 * 单独成块载入：Three.js 不拖慢窗口出现。打开和保存由左下角的票签负责，编辑器里不再放。
 * 整栋落位的选蓝图、施工计划和导出交给后端。
 */
export default function Editor({ theme, ...editor }: Props) {
  const { choice, night, next, choose } = theme;
  const sky = (
    <ViewButton
      icon={night ? "moon" : "sun"}
      title={`昼夜：${LABELS[choice]}。单击换成${LABELS[next]}`}
      onClick={() => choose(next)}
    >
      {LABELS[choice]}
    </ViewButton>
  );
  return <IslandEditor {...editor} host={null} placing={desktopPlacing} night={night} extras={sky} />;
}

const LABELS: Record<ThemeChoice, string> = { system: "随系统", light: "白天", dark: "夜晚" };
