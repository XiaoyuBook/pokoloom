import { GamepadSession } from "@pokoloom/virtual-gamepad";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { CaptureController, DeviceController } from "./api";
import "./styles.css";

// 整个应用只建一次。切换页面不影响设备连接。
const devices = new DeviceController();
const capture = new CaptureController();
const gamepad = new GamepadSession(devices);
// 有未保存的改动时，刷新会弹出浏览器的确认框，那时按不到急停。
addEventListener("beforeunload", () => gamepad.releaseAll());
// 右键菜单里的「打印」同样会挡住急停。输入框保留复制、粘贴的菜单。
addEventListener("contextmenu", (event) => {
  if (!(event.target as Element).closest("input, textarea")) event.preventDefault();
});

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App gamepad={gamepad} devices={devices} capture={capture} />
  </StrictMode>,
);
