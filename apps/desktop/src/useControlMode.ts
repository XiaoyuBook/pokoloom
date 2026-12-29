import { describeConnection } from "@pokoloom/virtual-gamepad";
import type { ControlMode, GamepadSession, SessionView } from "@pokoloom/virtual-gamepad";
import { useEffect, useState } from "react";

const KEY = "pokoloom.gamepad.mode";
function stored(): ControlMode {
  try {
    return localStorage.getItem(KEY) === "pointer" ? "pointer" : "gamepad";
  } catch {
    return "gamepad";
  }
}

/** 连着时以设备为准。没有连接时是连接后要用的，默认与上次相同。 */
export function useControlMode(
  session: GamepadSession,
  view: SessionView,
): [ControlMode, (mode: ControlMode) => void] {
  const { mode, device, connection } = view.controller;
  const [wanted, setWanted] = useState(stored);
  useEffect(() => {
    if (connection !== "connected") return;
    setWanted(mode);
    try {
      localStorage.setItem(KEY, mode);
    } catch {
      // 存不下时只在本次运行中生效。
    }
  }, [connection, mode]);

  const { state } = describeConnection(view);
  const linked = state !== "disconnected" && state !== "stopped";
  const supported = device?.capabilities.modes.includes(wanted) ?? true;
  const choose = (next: ControlMode) => {
    setWanted(next);
    if (linked) void session.setMode(next);
  };
  return [linked ? mode : supported ? wanted : "gamepad", choose];
}
