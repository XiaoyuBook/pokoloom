import { GamepadSession } from "@pokoloom/virtual-gamepad";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { CaptureController, DeviceController, PadController } from "./api";
import { limitContextMenu } from "./contextMenu";
import "@pokoloom/island-editor/style.css";
import "@pokoloom/virtual-gamepad/style.css";
import "./styles.css";

// 整个应用只建一次。重新渲染不影响设备连接。
const devices = new DeviceController();
const capture = new CaptureController();
const gamepad = new GamepadSession(devices);
const pad = new PadController();
addEventListener("contextmenu", limitContextMenu);

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App gamepad={gamepad} devices={devices} pad={pad} capture={capture} />
  </StrictMode>,
);
