import { VirtualGamepad, parseSettings } from "@pokoloom/virtual-gamepad";
import type { GamepadSession, GamepadSettings } from "@pokoloom/virtual-gamepad";
import "@pokoloom/virtual-gamepad/style.css";
import { useState } from "react";
import type { DeviceController } from "../api";
import { DevicePanel } from "../components/DevicePanel";

const KEY = "pokoloom.gamepad";

function load(): GamepadSettings {
  try {
    return parseSettings(JSON.parse(localStorage.getItem(KEY) ?? "null"));
  } catch {
    return parseSettings(null);
  }
}

interface Props {
  session: GamepadSession;
  devices?: DeviceController | undefined;
}

export function GamepadPage({ session, devices }: Props) {
  const [settings, setSettings] = useState(load);
  const change = (next: GamepadSettings) => {
    setSettings(next);
    try {
      localStorage.setItem(KEY, JSON.stringify(next));
    } catch {
      // 存不下时只在本次运行中生效。
    }
  };
  return (
    <>
      {devices && <DevicePanel devices={devices} />}
      <VirtualGamepad session={session} settings={settings} onSettingsChange={change} hostStop />
    </>
  );
}
