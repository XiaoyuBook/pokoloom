import { KeyMap, describeConnection } from "@pokoloom/virtual-gamepad";
import type { ControlMode, GamepadSession, SessionView } from "@pokoloom/virtual-gamepad";
import "@pokoloom/virtual-gamepad/style.css";
import { useCallback, useEffect, useState, useSyncExternalStore } from "react";
import type { CaptureController, DeviceController, PadController } from "../api";
import { CaptureScreen } from "../components/CaptureScreen";
import { DevicePanel } from "../components/DevicePanel";
import { PadPanel } from "../components/PadPanel";

interface Props {
  session: GamepadSession;
  devices: DeviceController | undefined;
  pad: PadController;
  capture: CaptureController;
}

/** 连接设备、打开悬浮窗、看主机画面和改键位。真正操作主机的是悬浮窗，离开这一页也不受影响。 */
export function GamepadPage({ session, devices, pad, capture }: Props) {
  const view = useSyncExternalStore(session.subscribe, session.getView);
  const { open, grab, settings } = useSyncExternalStore(pad.subscribe, pad.getState);
  const [mode, setMode] = useControlMode(session, view);

  // 单击画面就开始操作，与单击悬浮窗相同。
  const wanted = mode === "pointer" ? "all" : "keys";
  const click = open && view.ready && grab !== wanted
    ? {
        hint: mode === "pointer" ? "单击画面，把鼠标交给主机。" : "单击画面继续操作。",
        run: () => pad.enter(wanted),
      }
    : null;
  // 等着按下新键位时，键盘要归电脑。
  const onRecording = useCallback(
    (recording: boolean) => {
      if (recording) pad.typing();
    },
    [pad],
  );

  return (
    <div className="pl-app-play">
      <div className="pl-app-panel">
        <DevicePanel session={session} devices={devices} mode={mode} />
        <PadPanel session={session} pad={pad} mode={mode} onMode={setMode} />
      </div>
      <div className="pl-app-play-main">
        <CaptureScreen capture={capture} click={click} />
        <section aria-labelledby="pl-app-keys">
          <h2 id="pl-app-keys">键位</h2>
          <KeyMap
            session={session}
            mode={mode}
            settings={settings}
            onChange={(next) => pad.change(next)}
            onRecording={onRecording}
          />
        </section>
      </div>
    </div>
  );
}

const MODE_KEY = "pokoloom.gamepad.mode";
function loadMode(): ControlMode {
  try {
    return localStorage.getItem(MODE_KEY) === "pointer" ? "pointer" : "gamepad";
  } catch {
    return "gamepad";
  }
}

/** 连着时以设备为准。没有连接时是连接后要用的，默认与上次相同。 */
function useControlMode(session: GamepadSession, view: SessionView): [ControlMode, (mode: ControlMode) => void] {
  const { mode, device, connection } = view.controller;
  const [wanted, setWanted] = useState(loadMode);
  useEffect(() => {
    if (connection !== "connected") return;
    setWanted(mode);
    try {
      localStorage.setItem(MODE_KEY, mode);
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
