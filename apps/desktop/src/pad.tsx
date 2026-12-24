import { GamepadSession } from "@pokoloom/virtual-gamepad";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { DeviceController, PadOverlay } from "./api";
import { FloatingPad } from "./components/FloatingPad";
import "./styles.css";

// 悬浮窗的入口，见 `pad.html`。主窗口的入口是 `main.tsx`。
const devices = new DeviceController({ follow: true });
const session = new GamepadSession(devices);
const pad = new PadOverlay();

// 先取到设备状态再显示，免得闪过「未连接」。
await devices.started;
createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <FloatingPad session={session} pad={pad} />
  </StrictMode>,
);
