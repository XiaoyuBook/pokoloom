import { describeConnection, describeRelease, describeStop, describeStopButton } from "@pokoloom/virtual-gamepad";
import type { GamepadSession } from "@pokoloom/virtual-gamepad";
import { useSyncExternalStore } from "react";
import { DEVICES } from "../api";
import type { CaptureController, DeviceController } from "../api";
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

interface BannerProps {
  gamepad: GamepadSession;
  devices?: DeviceController | undefined;
}

/** 急停、断线之后的结果，在任何页面都能看到。 */
export function StopResultBanner({ gamepad, devices }: BannerProps) {
  const view = useSyncExternalStore(gamepad.subscribe, gamepad.getView);
  const report = describeStop(view);
  return (
    <div className="pl-app-stop-result" role="alert">
      {report && (
        <p data-result={report.result}>
          <strong>{report.title}</strong>
          {report.next}
        </p>
      )}
      {devices && <Unreleased devices={devices} said={report !== null && view.controller.release !== null} />}
    </div>
  );
}

/** 之前用过、没有回报过松键的开发板。换了设备也留着。`said`：最近一次已经在上面说过。 */
function Unreleased({ devices, said }: { devices: DeviceController; said: boolean }) {
  const { view } = useSyncExternalStore(devices.subscribe, devices.getDevices);
  return view?.unreleased
    .filter(({ latest }) => !(latest && said))
    .map((release, index) => {
      const { title, next } = describeRelease(release);
      return (
        <p key={index} data-result={release.result}>
          <strong>
            之前用的「{DEVICES[release.device].name}」（{release.port}），{title}
          </strong>
          {next}这块开发板重新连上后不再提醒。
        </p>
      );
    });
}
