import { ComingSoon } from "../components/ComingSoon";

/**
 * `packages/virtual-gamepad` 的挂载位置。
 * 接入时用手柄组件替换下面的说明，并在 `main.tsx` 引入它的 `style.css`。
 * 输入后端接通之前，组件必须处于未连接状态，不能让人以为按键已经发出。
 */
export function VirtualGamepadSlot() {
  return (
    <div className="pl-app-slot">
      <ComingSoon
        title="手动操作"
        plans={[
          "用鼠标或键盘按下手柄按键、推动摇杆",
          "锁定按住某个键，并随时一键全部松开",
          "看到每次按键是否真正送达设备",
        ]}
      />
    </div>
  );
}
