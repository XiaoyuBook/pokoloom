import { KeyMap } from "@pokoloom/virtual-gamepad";
import type { ControlMode, GamepadSession } from "@pokoloom/virtual-gamepad";
import { useCallback, useSyncExternalStore } from "react";
import type { PadController } from "../api";
import { Letter } from "../desk/Letter";

interface Props {
  session: GamepadSession;
  pad: PadController;
  mode: ControlMode;
  onClose: () => void;
}

/** 键位图。 */
export function KeysSheet({ session, pad, mode, onClose }: Props) {
  const { settings } = useSyncExternalStore(pad.subscribe, pad.getState);
  // 等着按下新键位时，键盘要归电脑。
  const onRecording = useCallback(
    (recording: boolean) => {
      if (recording) pad.typing();
    },
    [pad],
  );
  return (
    <Letter
      wide
      from="device"
      title="键位"
      onClose={onClose}
      cover={<p>{mode === "pointer" ? "用键盘和鼠标时" : "只用键盘时"}</p>}
    >
      <div className="pl-fold">
        <KeyMap
          session={session}
          mode={mode}
          settings={settings}
          onChange={(next) => pad.change(next)}
          onRecording={onRecording}
        />
      </div>
    </Letter>
  );
}
