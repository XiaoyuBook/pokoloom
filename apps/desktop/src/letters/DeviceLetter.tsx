import { Numeral } from "@pokoloom/island-editor/paper";
import { describeConnection, describePad } from "@pokoloom/virtual-gamepad";
import type { ControlMode, GamepadSession, PadSize, SessionView } from "@pokoloom/virtual-gamepad";
import { useCallback, useEffect, useState, useSyncExternalStore } from "react";
import { DEVICES } from "../api";
import type { DeviceController, DeviceKind, HostLink, PadController } from "../api";
import { Fold, Letter, Strip } from "../desk/Letter";
import { useEscape } from "../desk/useEscape";
import { issueMessage } from "../messages";

const KINDS = Object.keys(DEVICES) as DeviceKind[];
const MODES: [ControlMode, string][] = [
  ["gamepad", "键盘"],
  ["pointer", "键盘和鼠标"],
];
const SIZES: [PadSize, string][] = [
  ["s", "小"],
  ["m", "中"],
  ["l", "大"],
];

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
  pad: PadController;
  /** 连接后用哪种控制方式。 */
  mode: ControlMode;
  onMode: (mode: ControlMode) => void;
  /** 打开键位图。 */
  onKeys: () => void;
  onClose: () => void;
}

/** 选择、连接和断开设备，设定手柄。连接后显示主机的情况，并提供不常用的设备操作。 */
export function DeviceLetter({ session, devices, pad, mode, onMode, onKeys, onClose }: Props) {
  const view = useSyncExternalStore(session.subscribe, session.getView);
  const { connection, device } = view.controller;
  const chosen = useSyncExternalStore(
    devices?.subscribe ?? session.subscribe,
    () => devices?.getDevices().chosen ?? device !== null,
  );
  const port = useSyncExternalStore(
    devices?.subscribe ?? session.subscribe,
    () => devices?.getDevices().choice?.port ?? null,
  );
  const { state, label } = describeConnection(view);
  const linked = connection === "connecting" || connection === "connected";
  // 急停之后连接可能还在，但要重新连接才能继续。
  const halted = state === "stopped";
  const problem = describeProblem(view);
  const action =
    linked && !halted ? (
      <button type="button" className="pl-button" onClick={() => void session.disconnect()}>
        {connection === "connecting" ? "取消" : "断开"}
      </button>
    ) : (
      <button
        type="button"
        className="pl-button pl-primary"
        disabled={!chosen || view.stop?.phase === "pending"}
        onClick={() => void session.connect(mode)}
      >
        {halted ? "重新连接" : "连接"}
      </button>
    );
  return (
    <Letter
      from="device"
      title={linked && device ? device.name : "输入设备"}
      steady={!linked}
      onClose={onClose}
      cover={
        <>
          {linked && port && <Numeral size={44}>{port}</Numeral>}
          <div className="pl-app-letter-line">
            <p>
              {linked && device ? device.detail : "接上开发板，就能用电脑操作主机。"}
              {state !== "disconnected" && state !== "connected" && <strong>{label}</strong>}
            </p>
            {linked && !halted && action}
          </div>
        </>
      }
    >
      <Fold>
        {!linked && devices && <DevicePicker devices={devices} />}
        {connection === "connected" && devices && <HostStatus devices={devices} />}
        {(!linked || halted) && <div className="pl-app-actions">{action}</div>}
        <p role="status">{problem ?? (connection === "connecting" ? "正在连接，最多需要几秒。" : null)}</p>
      </Fold>
      <PadOptions session={session} pad={pad} mode={mode} onMode={onMode} onKeys={onKeys} />
    </Letter>
  );
}

function describeProblem({ controller: { error, occupied, operating }, failed }: SessionView): string | null {
  if (error) return error;
  if (occupied) return "自动施工正在使用设备，手动按键不会生效。急停仍可使用。";
  if (operating) return "设备正在处理上一项操作，期间按键不起作用，完成后可继续。";
  return failed ? "操作没有完成，请再试一次。" : null;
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

  // 浏览器里没有设备可选，原因由会话写在下面。
  if (!available) return null;
  const names = ports.state === "listed" ? ports.names : [];
  const problem = ports.state === "failed" ? issueMessage(ports.code) : null;
  return (
    <>
      <div className="pl-app-picks" role="group" aria-label="设备类型">
        {KINDS.map((kind) => {
          const { name, detail, needsPort } = DEVICES[kind];
          return (
            <button
              key={kind}
              type="button"
              className="pl-app-pick"
              data-spare={!needsPort || undefined}
              aria-pressed={choice?.kind === kind}
              onClick={() => devices.select({ kind, port: null })}
            >
              <b>{name}</b>
              <small>{needsPort ? detail : "不连接硬件，用来熟悉界面"}</small>
            </button>
          );
        })}
      </div>
      {needsPort && (
        <div className="pl-app-ports">
          <div className="pl-app-actions" role="group" aria-label="串口">
            {names.map((name) => (
              <button
                key={name}
                type="button"
                className="pl-app-port"
                aria-pressed={choice.port === name}
                onClick={() => devices.select({ ...choice, port: name })}
              >
                <Numeral size={20}>{name}</Numeral>
              </button>
            ))}
            {ports.state === "listed" && names.length === 0 && <span>没有串口</span>}
            <button
              type="button"
              className="pl-link"
              disabled={ports.state === "loading"}
              onClick={() => void refresh()}
            >
              {ports.state === "loading" ? "正在查找…" : "刷新串口"}
            </button>
          </div>
        </div>
      )}
      {choice && DEVICES[choice.kind].capabilities.holdsOnLinkLoss && (
        <p className="pl-app-warning">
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
    </>
  );
}

function HostStatus({ devices }: { devices: DeviceController }) {
  const { view } = useSyncExternalStore(devices.subscribe, devices.getDevices);
  if (!view?.capabilities) return null;
  return (
    <>
      {view.capabilities.holdsOnLinkLoss && (
        <p className="pl-app-warning">
          <strong>拔线之前先断开，</strong>不然最后按着的键会一直按下去。
        </p>
      )}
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

interface HostActionsProps {
  devices: DeviceController;
  actions: string[];
  disabled: boolean;
}

/** 设备没有的操作也列出来，但不能点。都会影响与主机的连接，先说明后果再执行。 */
function HostActions({ devices, actions, disabled }: HostActionsProps) {
  const [asking, setAsking] = useState<string | null>(null);
  const [result, setResult] = useState<string | null>(null);
  const missing = Object.keys(HOST_ACTIONS).some((action) => !actions.includes(action));
  useEscape(asking !== null, () => setAsking(null));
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
      <div className="pl-app-actions">
        {Object.entries(HOST_ACTIONS).map(([action, { label }]) => (
          <button
            key={action}
            type="button"
            className="pl-button"
            disabled={disabled || !actions.includes(action)}
            aria-pressed={asking === action}
            onClick={() => setAsking(asking === action ? null : action)}
          >
            {label}
          </button>
        ))}
      </div>
      {missing && <p className="pl-app-hint">不能点的操作这个设备不支持，请在主机或开发板上完成。</p>}
      {asking && (
        <div className="pl-app-warning" role="group" aria-label={`确认${HOST_ACTIONS[asking]!.label}`}>
          <p>{HOST_ACTIONS[asking]!.effect}执行前会先尝试松开全部按键，并等待固件确认。</p>
          <div className="pl-app-actions">
            <button type="button" className="pl-button pl-primary" disabled={disabled} onClick={() => void run(asking)}>
              {HOST_ACTIONS[asking]!.label}
            </button>
            <button type="button" className="pl-button" onClick={() => setAsking(null)}>
              返回
            </button>
          </div>
        </div>
      )}
      <p role="status">{result}</p>
    </details>
  );
}

/** 手柄怎么用：控制方式、浮窗大小和键位。打开和关闭在右下角。 */
function PadOptions({ session, pad, mode, onMode, onKeys }: Omit<Props, "devices" | "onClose">) {
  const view = useSyncExternalStore(session.subscribe, session.getView);
  const state = useSyncExternalStore(pad.subscribe, pad.getState);
  const { open, settings } = state;
  const { state: link } = describeConnection(view);
  const capabilities = view.controller.device?.capabilities;
  const missing = capabilities?.unsupportedReason;
  // 正在连接、处理或施工时不能换。没有连接时，选的是连接后要用的。
  const busy = link === "connecting" || link === "occupied" || (link === "connected" && !view.ready);

  const status = () => {
    if (!state.available) return "浮窗在浏览器里打不开，需要桌面软件。";
    if (open) return `浮窗已打开：${describePad(view, state, false).label}。`;
    if (link !== "connected") return "连上后，点右下角的「手柄」弹出浮窗。";
    const mouse = mode === "pointer" ? "按 Tab 或单击浮窗，再把鼠标也交给主机。" : "";
    return `点右下角的「手柄」，键位图上的键就都归主机，在别的窗口里按也一样。${mouse}按 Esc 关闭，键盘还给电脑。`;
  };
  return (
    <Fold title="手柄">
      <dl className="pl-app-rows">
        <dt>控制方式</dt>
        <dd>
          <Strip
            label="控制方式"
            value={mode}
            options={MODES}
            disabled={(value) => busy || capabilities?.modes.includes(value) === false}
            onChange={onMode}
          />
        </dd>
        <dt>浮窗大小</dt>
        <dd>
          <Strip
            label="浮窗大小"
            value={settings.size}
            options={SIZES}
            onChange={(size) => pad.change({ ...settings, size })}
          />
        </dd>
        <dt>键位</dt>
        <dd>
          <button type="button" className="pl-link" onClick={onKeys}>
            查看和修改
          </button>
        </dd>
      </dl>
      {missing && <p className="pl-app-hint">不能选的控制方式和键位图上的虚线键不可用：{missing}。</p>}
      <p role="status">{status()}</p>
      {open && (
        <dl className="pl-app-rows" aria-label="在浮窗上">
          <dt>左键单击</dt>
          <dd>{mode === "pointer" ? "把鼠标交给主机" : "暂停或继续"}</dd>
          <dt>拖动</dt>
          <dd>移动浮窗</dd>
          <dt>右键单击</dt>
          <dd>回到初始位置</dd>
          <dt>中键单击</dt>
          <dd>关闭</dd>
        </dl>
      )}
    </Fold>
  );
}
