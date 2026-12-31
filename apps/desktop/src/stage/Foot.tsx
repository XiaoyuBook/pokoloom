import { describeConnection, describePad, keyLabel } from "@pokoloom/virtual-gamepad";
import type { ControlMode, GamepadSession, PadSettings } from "@pokoloom/virtual-gamepad";
import { useSyncExternalStore } from "react";
import { isCapturing } from "../api";
import type { CaptureController, PadController } from "../api";
import { CaptureRate, describeCapture } from "../components/capture";
import { useStage } from "./Stage";

interface Props {
  gamepad: GamepadSession;
  pad: PadController;
  capture: CaptureController;
  mode: ControlMode;
  /** 现在单击画面会怎样。 */
  hint: string | undefined;
}

/** 游戏铺满时，画面下面的白边上写着：键盘此刻归谁，哪个键管什么。 */
export function Foot({ gamepad, pad, capture, mode, hint }: Props) {
  const { lead, layout, moving } = useStage();
  const view = useSyncExternalStore(gamepad.subscribe, gamepad.getView);
  const state = useSyncExternalStore(pad.subscribe, pad.getState);
  const picture = useSyncExternalStore(capture.subscribe, capture.getState);
  if (lead !== "game" || moving || !isCapturing(picture.view)) return null;

  // 画面停了就看不到主机在做什么，这句话比键盘归谁要紧。
  const stale = describeCapture(picture).state === "stalled";
  const simulated = view.controller.device?.simulated;
  const text = stale
    ? "画面已停，先不要继续操作。"
    : state.open
      ? (simulated ? "模拟设备：" : "") + (hint ?? describePad(view, state, false).label)
      : describeConnection(view).state === "connected"
        ? simulated
          ? "点「手柄」试试，按键不会发到任何主机。"
          : "点「手柄」，用键盘操作主机。"
        : "连上设备，就能在这里操作主机。";
  const { x, y, width, height } = layout.line;
  return (
    <div className="pl-app-foot" style={{ left: x, top: y, width, height }}>
      <p role="status">{text}</p>
      {!stale && state.open && state.grab !== "paused" ? (
        <Keys mode={mode} settings={state.settings} />
      ) : (
        <CaptureRate capture={capture} />
      )}
    </div>
  );
}

function Keys({ mode, settings }: { mode: ControlMode; settings: PadSettings }) {
  const keys = settings.keys[mode];
  const stick = (side: "left" | "right") =>
    (["Up", "Left", "Down", "Right"] as const).map((way) => keys[`${side}Stick${way}`]);
  const rows: [string, (string | null)[]][] = [
    ["左摇杆", stick("left")],
    ["右摇杆", stick("right")],
    ["A", [keys.a]],
    ["B", [keys.b]],
    ["X", [keys.x]],
    ["Y", [keys.y]],
  ];
  return (
    <dl className="pl-app-keys" aria-label="键位">
      {rows.map(([name, codes]) => {
        const labels = codes.filter((code) => code !== null).map(keyLabel);
        return (
          labels.length > 0 && (
            <div key={name}>
              <dt>
                <kbd>{labels.join(" ")}</kbd>
              </dt>
              <dd>{name}</dd>
            </div>
          )
        );
      })}
    </dl>
  );
}
