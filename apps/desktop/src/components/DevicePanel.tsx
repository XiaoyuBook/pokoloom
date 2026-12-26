import { describeConnection } from "@pokoloom/virtual-gamepad";
import type { ControlMode, GamepadSession, SessionView } from "@pokoloom/virtual-gamepad";
import { useCallback, useEffect, useState, useSyncExternalStore } from "react";
import { DEVICES } from "../api";
import type { DeviceController, DeviceKind, HostLink } from "../api";
import { issueMessage } from "../messages";

const KINDS = Object.keys(DEVICES) as DeviceKind[];

/** 主机操作的说法，以及执行前要让用户知道的后果。 */
const HOST_ACTIONS: Record<string, { label: string; effect: string }> = {
  wake: { label: "唤醒主机", effect: "会尝试唤醒已配对、正在休眠的主机。" },
  pause: { label: "断开主机", effect: "手柄会与主机断开，直到选「重连主机」才恢复。" },
  connect: { label: "重连主机", effect: "会重新建立手柄与主机的连接，期间不能操作。" },
  gripLeft: { label: "只用左手柄", effect: "握持方式会立即写入开发板，手柄与主机短暂断开并重新配对。" },
  gripBoth: { label: "双手柄合用", effect: "握持方式会立即写入开发板，手柄与主机短暂断开并重新配对。" },
  gripRight: { label: "只用右手柄", effect: "握持方式会立即写入开发板，手柄与主机短暂断开并重新配对。" },
  regroup: { label: "重做配对按键", effect: "开发板会自己按配对键，期间不要按其他键。" },
};

interface Props {
  session: GamepadSession;
  /** 测试里只给会话时没有。 */
  devices: DeviceController | undefined;
  /** 连接后用哪种控制方式。 */
  mode: ControlMode;
}

/** 选择、连接和断开设备。连接后显示主机的情况，并提供不常用的设备操作。 */
export function DevicePanel({ session, devices, mode }: Props) {
  const view = useSyncExternalStore(session.subscribe, session.getView);
  const { connection, device } = view.controller;
  const chosen = useSyncExternalStore(
    devices?.subscribe ?? session.subscribe,
    () => devices?.getDevices().chosen ?? device !== null,
  );
  const linked = connection === "connecting" || connection === "connected";
  // 急停之后连接可能还在，但要重新连接才能继续。
  const halted = describeConnection(view).state === "stopped";
  const problem = describeProblem(view);
  return (
    <section className="pl-app-device" aria-label="输入设备">
      {!linked && devices && <DevicePicker devices={devices} />}
      {linked && device && (
        <p className="pl-app-device-name">
          <strong>{device.name}</strong>
          {device.simulated && <span className="pl-app-tag">模拟设备</span>}
          <span className="pl-app-hint">{device.detail}</span>
        </p>
      )}
      {connection === "connected" && devices && <HostStatus devices={devices} />}
      {linked && !halted ? (
        <button type="button" className="pl-app-button pl-app-secondary" onClick={() => void session.disconnect()}>
          {connection === "connecting" ? "取消" : "断开"}
        </button>
      ) : (
        <button
          type="button"
          className="pl-app-button"
          disabled={!chosen || view.stop?.phase === "pending"}
          onClick={() => void session.connect(mode)}
        >
          {halted ? "重新连接" : "连接"}
        </button>
      )}
      <p role="status">{problem}</p>
    </section>
  );
}

function describeProblem({ controller: { error, occupied, operating }, failed }: SessionView): string | null {
  if (error) return error;
  if (occupied) return "自动施工正在使用设备，手动按键不会生效。急停仍可使用。";
  if (operating) return "设备正在处理上一项操作，期间按键不起作用，完成后可继续。";
  return failed ? "操作没有完成，请再试一次。" : null;
}

function HostStatus({ devices }: { devices: DeviceController }) {
  const { view } = useSyncExternalStore(devices.subscribe, devices.getDevices);
  if (!view?.capabilities) return null;
  return (
    <>
      <p>主机：{view.host ? describeHost(view.host) : "这个设备不报告主机状态，按键有没有生效要看游戏画面"}</p>
      <HostActions
        devices={devices}
        actions={view.capabilities.hostActions}
        disabled={view.operating || view.occupied}
      />
    </>
  );
}

function describeHost(host: HostLink): string {
  if (host.pairing) return "开发板正在配对，请不要按键";
  if (host.waking) return "正在唤醒";
  if (host.paused) return "已断开，在「设备操作」里选「重连主机」恢复";
  const { leftReady, rightReady } = host;
  if (leftReady && rightReady) return "左右手柄都已连接";
  if (!leftReady && !rightReady) return "还没有连接，按键不会生效";
  const [on, off] = leftReady ? ["左", "右"] : ["右", "左"];
  const expected = host.grip === "both" || host.grip === null;
  return expected ? `只连接了${on}手柄，${off}手柄的按键不会生效` : `${on}手柄已连接`;
}

type Ports = { state: "loading" } | { state: "failed"; code: string } | { state: "listed"; names: string[] };

function DevicePicker({ devices }: { devices: DeviceController }) {
  const { available, choice } = useSyncExternalStore(devices.subscribe, devices.getDevices);
  const [ports, setPorts] = useState<Ports>({ state: "loading" });
  const needsPort = choice !== null && DEVICES[choice.kind].needsPort;

  const refresh = useCallback(async () => {
    setPorts({ state: "loading" });
    try {
      const names = await devices.ports();
      setPorts({ state: "listed", names });
      // 已拔掉的端口不能留着。
      const { choice } = devices.getDevices();
      if (choice?.port && !names.includes(choice.port)) devices.select({ ...choice, port: null });
    } catch (code) {
      setPorts({ state: "failed", code: String(code) });
    }
  }, [devices]);
  useEffect(() => {
    if (needsPort) void refresh();
  }, [needsPort, refresh]);

  // 浏览器里没有设备可选。
  if (!available) return null;
  const names = ports.state === "listed" ? ports.names : [];
  const problem = ports.state === "failed" ? issueMessage(ports.code) : null;
  return (
    <div className="pl-app-device-picker">
      <label>
        设备类型
        <select
          value={choice?.kind ?? ""}
          onChange={(event) => {
            const kind = event.target.value as DeviceKind | "";
            devices.select(kind ? { kind, port: null } : null);
          }}
        >
          <option value="">请选择</option>
          {KINDS.map((kind) => (
            <option key={kind} value={kind}>
              {DEVICES[kind].label}
            </option>
          ))}
        </select>
      </label>
      {needsPort && (
        <>
          <label>
            串口
            <select
              value={choice.port ?? ""}
              disabled={names.length === 0}
              onChange={(event) => devices.select({ ...choice, port: event.target.value || null })}
            >
              <option value="">{ports.state === "loading" ? "正在查找…" : names.length ? "请选择" : "没有串口"}</option>
              {names.map((name) => (
                <option key={name}>{name}</option>
              ))}
            </select>
          </label>
          <button
            type="button"
            className="pl-app-button pl-app-secondary"
            disabled={ports.state === "loading"}
            onClick={() => void refresh()}
          >
            刷新串口
          </button>
        </>
      )}
      {choice && DEVICES[choice.kind].capabilities.holdsOnLinkLoss && (
        <p className="pl-app-device-warning">
          <strong>断线后会一直按着最后的键。</strong>
          结束时先按「断开」或「急停」，再拔线。意外断线时，立即拔掉开发板的电。松键只能确认指令已写出，请以游戏画面为准。
        </p>
      )}
      <p className="pl-app-hint" role="status">
        {!choice
          ? "选好设备后点「连接」。软件不会自动连接任何设备。"
          : problem
            ? `${problem.title}。${problem.fix}`
            : !needsPort
              ? "用来熟悉界面，按键不会发到任何主机。"
              : ports.state === "listed" && names.length === 0
                ? "没有找到串口。检查连接线后刷新。"
                : "连接前请关闭网页控制台等占用串口的程序。"}
      </p>
    </div>
  );
}

interface HostActionsProps {
  devices: DeviceController;
  actions: string[];
  disabled: boolean;
}

/** 设备没有的操作也列出来，但不能点。都会影响与主机的连接，先说明后果再执行。不用模态框，急停始终按得到。 */
function HostActions({ devices, actions, disabled }: HostActionsProps) {
  const [asking, setAsking] = useState<string | null>(null);
  const [result, setResult] = useState<string | null>(null);
  const missing = Object.keys(HOST_ACTIONS).some((action) => !actions.includes(action));
  const run = async (action: string) => {
    setAsking(null);
    setResult(null);
    try {
      await devices.host(action);
      setResult(`设备已接受「${HOST_ACTIONS[action]?.label}」，结果以上方的主机状态为准。`);
    } catch (code) {
      const { title, fix } = issueMessage(String(code));
      setResult(`${title}。${fix}`);
    }
  };
  return (
    <details>
      <summary>设备操作</summary>
      <div className="pl-app-answers">
        {Object.entries(HOST_ACTIONS).map(([action, { label }]) => (
          <button
            key={action}
            type="button"
            className="pl-app-button pl-app-secondary"
            disabled={disabled || !actions.includes(action)}
            aria-pressed={asking === action}
            onClick={() => setAsking(asking === action ? null : action)}
          >
            {label}
          </button>
        ))}
      </div>
      {missing && <p>灰色的操作这个设备不支持，请在主机或开发板上完成。</p>}
      {asking && (
        <div className="pl-app-device-ask" role="group" aria-label={`确认${HOST_ACTIONS[asking]!.label}`}>
          <p>{HOST_ACTIONS[asking]!.effect}执行前会先尝试松开全部按键，并等待固件确认。</p>
          <div className="pl-app-answers">
            <button type="button" className="pl-app-button" disabled={disabled} onClick={() => void run(asking)}>
              {HOST_ACTIONS[asking]!.label}
            </button>
            <button type="button" className="pl-app-button pl-app-secondary" onClick={() => setAsking(null)}>
              返回
            </button>
          </div>
        </div>
      )}
      <p role="status">{result}</p>
    </details>
  );
}
