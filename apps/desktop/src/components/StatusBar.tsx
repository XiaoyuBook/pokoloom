import { describeConnection, describeStop, describeStopButton } from "@pokoloom/virtual-gamepad";
import type { GamepadSession } from "@pokoloom/virtual-gamepad";
import { useSyncExternalStore } from "react";
import type { CaptureController } from "../api";
import { describeCapture } from "./CapturePicker";

interface Props {
  gamepad: GamepadSession;
  capture: CaptureController;
  syncUncertain?: boolean;
}

/** 所有页面常驻，由手柄会话和采集通道的真实状态驱动。 */
export function StatusBar({ gamepad, capture, syncUncertain = false }: Props) {
  const captureState = useSyncExternalStore(capture.subscribe, capture.getState);
  const picture = describeCapture(captureState);
  const view = useSyncExternalStore(gamepad.subscribe, gamepad.getView);
  const link = describeConnection(view);
  const stop = describeStopButton(view);
  return (
    <header className="pl-app-bar">
      <span className="pl-app-brand">PokoLoom</span>
      {syncUncertain && <span role="status">未保存状态同步失败，关闭窗口将保守拦截</span>}
      <dl className="pl-app-devices" aria-label="设备状态">
        <div>
          <dt>采集画面</dt>
          <dd data-state={picture.state}>
            {picture.label}
            {captureState.view.unreleased && "（有设备未释放）"}
          </dd>
        </div>
        <div>
          <dt>输入设备</dt>
          <dd data-state={link.state}>
            {link.label}
            {view.controller.device?.simulated && "（模拟设备）"}
          </dd>
        </div>
      </dl>
      <button
        type="button"
        className="pl-app-estop"
        disabled={stop.disabled}
        aria-busy={stop.busy}
        title={stop.disabled ? "连接输入设备后才能使用" : undefined}
        onClick={() => void gamepad.emergencyStop()}
      >
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <path d="M7.5 1.5h9l6 6v9l-6 6h-9l-6-6v-9z" />
          <path d="M8 12h8" />
        </svg>
        <strong>急停</strong>
        <span>{stop.label}</span>
      </button>
    </header>
  );
}

/** 急停、断线之后的结果，在任何页面都能看到。 */
export function StopResultBanner({ gamepad }: { gamepad: GamepadSession }) {
  const report = describeStop(useSyncExternalStore(gamepad.subscribe, gamepad.getView));
  return (
    <div className="pl-app-stop-result" role="alert">
      {report && (
        <p data-result={report.result}>
          <strong>{report.title}</strong>
          {report.next}
        </p>
      )}
    </div>
  );
}
