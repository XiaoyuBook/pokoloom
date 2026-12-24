import { GamepadSession } from "@pokoloom/virtual-gamepad";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { CaptureController, DeviceController, PadController } from "./api";
import { isTextField, limitContextMenu } from "./contextMenu";
import "./styles.css";

// 整个应用只建一次。切换页面不影响设备连接。
const devices = new DeviceController();
const capture = new CaptureController();
const gamepad = new GamepadSession(devices);
const pad = new PadController();
addEventListener("contextmenu", limitContextMenu);
// 键盘正归主机时，字打不进来。
addEventListener("focusin", (event) => {
  if (isTextField(event.target)) pad.typing();
});

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App gamepad={gamepad} devices={devices} pad={pad} capture={capture} />
  </StrictMode>,
);
