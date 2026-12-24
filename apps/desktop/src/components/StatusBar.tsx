import { describeConnection, describeRelease, describeStop, describeStopButton } from "@pokoloom/virtual-gamepad";
import type { GamepadSession, SessionView } from "@pokoloom/virtual-gamepad";
import { useSyncExternalStore } from "react";
import { DEVICES } from "../api";
import type { CaptureController, DeviceController, DeviceState, DeviceView, GamepadView } from "../api";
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

const NOOP_SUBSCRIBE = () => () => {};
const EMPTY_DEVICES: DeviceState = { available: false, choice: null, chosen: false, view: null };
const getEmptyDevices = () => EMPTY_DEVICES;
type UnreleasedBoard = GamepadView["unreleased"][number];

/** 主横幅已经明确涵盖同一块真板（且附带其端口名）时返回该条，避免下方重复显示。 */
function matchPrimaryUnreleased(
  view: SessionView,
  report: ReturnType<typeof describeStop>,
  raw: DeviceView | null,
): UnreleasedBoard | null {
  if (report === null || report.result === "pending") return null;
  if (view.stop?.phase !== "done" || view.controller.connection === "connecting") return null;
  const release = raw?.release ?? null;
  if (release === null || view.controller.release !== release) return null;
  if (release.generation !== view.controller.generation) return null;
  if (view.stop.cause !== release.cause || view.stop.result !== release.result) return null;
  return (
    raw?.unreleased.find(
      (one) =>
        one.latest &&
        one.device === release.device &&
        one.cause === release.cause &&
        one.result === release.result &&
        one.holdsOnLinkLoss === release.holdsOnLinkLoss,
    ) ?? null
  );
}

/** 急停、断线之后的结果，在任何页面都能看到。 */
export function StopResultBanner({ gamepad, devices }: BannerProps) {
  const view = useSyncExternalStore(gamepad.subscribe, gamepad.getView);
  const deviceState = useSyncExternalStore(
    devices ? devices.subscribe : NOOP_SUBSCRIBE,
    devices ? devices.getDevices : getEmptyDevices,
  );
  const report = describeStop(view);
  const primaryBoard = matchPrimaryUnreleased(view, report, deviceState.view);
  return (
    <div className="pl-app-stop-result" role="alert">
      {report && (
        <p data-result={report.result}>
          <strong>
            {primaryBoard && `「${DEVICES[primaryBoard.device].name}」（${primaryBoard.port}）`}
            {report.title}
          </strong>
          {report.next}
        </p>
      )}
      {deviceState.view && <Unreleased unreleased={deviceState.view.unreleased} covered={primaryBoard} />}
    </div>
  );
}

/** 之前用过、没有回报过松键的开发板。换了设备也留着。`covered`：已在主横幅带端口显示过。 */
function Unreleased({
  unreleased,
  covered,
}: {
  unreleased: readonly UnreleasedBoard[];
  covered: UnreleasedBoard | null;
}) {
  return unreleased
    .filter((one) => one !== covered)
    .map((release) => {
      const { title, next } = describeRelease(release);
      return (
        <p key={`${release.device}:${release.port}`} data-result={release.result}>
          <strong>
            之前用的「{DEVICES[release.device].name}」（{release.port}），{title}
          </strong>
          {next}这块开发板重新连上后不再提醒。
        </p>
      );
    });
}
