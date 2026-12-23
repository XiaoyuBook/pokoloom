import type { ControllerClient, ControllerState } from "@pokoloom/virtual-gamepad";

const STATE: ControllerState = {
  connection: "disconnected",
  generation: 0,
  lastSeq: 0,
  mode: "gamepad",
  device: null,
  release: null,
  error: "这个版本还没有接入输入设备，暂时不能连接。",
};

/**
 * 手动控制通道。Rust 端尚未接入，因此始终是未连接状态，不模拟任何设备。
 * 接入时在这里换成调用 Tauri 命令的实现。急停、状态栏和手柄页已按这个接口工作；
 * 选择设备、断线后的恢复步骤，以及系统对话框打开时如何急停，还需要另做界面。
 */
export function createController(): ControllerClient {
  return {
    getState: () => STATE,
    subscribe: () => () => {},
    connect: () => Promise.reject(new Error("输入后端未接入")),
    disconnect: () => Promise.resolve(),
    submit: () => Promise.resolve({ status: "rejected", reason: "notConnected" }),
    // 没有设备可以确认松键，不能报告成功。
    emergencyStop: () => Promise.resolve("unconfirmed"),
  };
}
