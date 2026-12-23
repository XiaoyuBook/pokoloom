import { ComingSoon } from "../components/ComingSoon";

/**
 * `packages/island-editor` 的挂载位置。
 * 接入时用编辑器组件替换下面的说明，并在 `main.tsx` 引入它的 `style.css`。
 * 外层 `pl-app-slot` 占满剩余高度，组件按容器尺寸布局即可。
 */
export function IslandEditorSlot() {
  return (
    <div className="pl-app-slot">
      <ComingSoon
        title="三维沙盘"
        plans={[
          "旋转、缩放海岛，逐层查看地形和建筑",
          "把蓝图拖到沙盘上选址，提前看到冲突",
          "区分已核对的方块、计划中的方块和还没观测到的区域",
        ]}
      />
    </div>
  );
}
