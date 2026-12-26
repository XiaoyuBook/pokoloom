import { VirtualGamepad, parseSettings } from "@pokoloom/virtual-gamepad";
import type { GamepadSession, GamepadSettings } from "@pokoloom/virtual-gamepad";
import "@pokoloom/virtual-gamepad/style.css";
import { useState, useSyncExternalStore } from "react";
import { isCapturing } from "../api";
import type { CaptureController, DeviceController } from "../api";
import { CaptureScreen } from "../components/CaptureScreen";
import type { Emphasis } from "../components/CaptureScreen";
import { DevicePanel } from "../components/DevicePanel";

const KEY = "pokoloom.gamepad";
const EMPHASIS_KEY = "pokoloom.gamepad.emphasis";

function load(): GamepadSettings {
  try {
    return parseSettings(JSON.parse(localStorage.getItem(KEY) ?? "null"));
  } catch {
    return parseSettings(null);
  }
}

function loadEmphasis(): Emphasis {
  try {
    return localStorage.getItem(EMPHASIS_KEY) === "screen" ? "screen" : "gamepad";
  } catch {
    return "gamepad";
  }
}

function save(key: string, value: string): void {
  try {
    localStorage.setItem(key, value);
  } catch {
    // 存不下时只在本次运行中生效。
  }
}

interface Props {
  session: GamepadSession;
  devices?: DeviceController | undefined;
  capture: CaptureController;
}

export function GamepadPage({ session, devices, capture }: Props) {
  const [settings, setSettings] = useState(load);
  const change = (next: GamepadSettings) => {
    setSettings(next);
    save(KEY, JSON.stringify(next));
  };
  const [emphasis, setEmphasis] = useState(loadEmphasis);
  const emphasize = (next: Emphasis) => {
    setEmphasis(next);
    save(EMPHASIS_KEY, next);
  };
  const { view } = useSyncExternalStore(capture.subscribe, capture.getState);
  return (
    <>
      {devices && <DevicePanel devices={devices} />}
      <VirtualGamepad
        session={session}
        settings={settings}
        onSettingsChange={change}
        hostStop
        emphasis={emphasis}
        screenDraggable={isCapturing(view)}
        screen={<CaptureScreen capture={capture} emphasis={emphasis} onEmphasis={emphasize} />}
      />
    </>
  );
}
