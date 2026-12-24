import { Pad } from "@pokoloom/virtual-gamepad";
import type { GamepadSession } from "@pokoloom/virtual-gamepad";
import "@pokoloom/virtual-gamepad/style.css";
import { useEffect, useSyncExternalStore } from "react";
import { savedSize } from "../api";
import type { PadOverlay } from "../api";
import { useTheme } from "../theme";

/** 悬浮窗的全部内容。大小和主题跟着主窗口的设置变。 */
export function FloatingPad({ session, pad }: { session: GamepadSession; pad: PadOverlay }) {
  useTheme();
  const size = useSyncExternalStore(onStorage, savedSize);
  useEffect(() => pad.start(), [pad]);
  return <Pad session={session} pad={pad} size={size} />;
}

function onStorage(changed: () => void): () => void {
  addEventListener("storage", changed);
  return () => removeEventListener("storage", changed);
}
