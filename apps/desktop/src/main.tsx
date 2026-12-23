import { GamepadSession } from "@pokoloom/virtual-gamepad";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { createController } from "./api";
import "./styles.css";

// 整个应用只建一次。切换页面不影响设备连接。
const gamepad = new GamepadSession(createController());

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App gamepad={gamepad} />
  </StrictMode>,
);
