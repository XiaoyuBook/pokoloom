import { describeConnection, describePad } from "@pokoloom/virtual-gamepad";
import type { ControlMode, GamepadSession, PadSize } from "@pokoloom/virtual-gamepad";
import { useId, useSyncExternalStore } from "react";
import type { PadController } from "../api";
import { issueMessage } from "../messages";

const MODES: [ControlMode, string][] = [
  ["gamepad", "键盘"],
  ["pointer", "键盘和鼠标"],
];
const SIZES: [PadSize, string][] = [
  ["s", "小"],
  ["m", "中"],
  ["l", "大"],
];

interface Props {
  session: GamepadSession;
  pad: PadController;
  mode: ControlMode;
  onMode: (mode: ControlMode) => void;
}

/** 选控制方式，打开和关闭悬浮窗。 */
export function PadPanel({ session, pad, mode, onMode }: Props) {
  const view = useSyncExternalStore(session.subscribe, session.getView);
  const state = useSyncExternalStore(pad.subscribe, pad.getState);
  const { open, opening, settings } = state;
  const { state: link } = describeConnection(view);
  const capabilities = view.controller.device?.capabilities;
  const missing = capabilities?.unsupportedReason;
  // 正在连接、处理或施工时不能换。没有连接时，选的是连接后要用的。
  const busy = link === "connecting" || link === "occupied" || (link === "connected" && !view.ready);

  const status = () => {
    if (!state.available) return "浏览器里不能打开，需要桌面软件。";
    if (state.problem) {
      const { title, fix } = issueMessage(state.problem);
      return `${title}。${fix}`;
    }
    if (open) return `悬浮窗已打开：${describePad(view, state, false).label}。`;
    if (link !== "connected") return "先连接设备。";
    const mouse = mode === "pointer" ? "按 Tab 或单击悬浮窗，再把鼠标也交给主机。" : "";
    return `打开后，键位图上的键都归主机，在别的窗口里按也一样。${mouse}按 Esc 随时还给电脑。`;
  };

  return (
    <section aria-label="悬浮窗">
      <Switch
        legend="控制方式"
        value={mode}
        options={MODES}
        disabled={(value) => busy || capabilities?.modes.includes(value) === false}
        onChange={onMode}
      />
      {missing && <p className="pl-app-hint">灰色的选项和键位图上的虚线键不可用：{missing}。</p>}
      <Switch
        legend="悬浮窗大小"
        value={settings.size}
        options={SIZES}
        onChange={(size) => pad.change({ ...settings, size })}
      />
      {open ? (
        <button type="button" className="pl-app-button pl-app-secondary" onClick={() => pad.close()}>
          关闭虚拟手柄
        </button>
      ) : (
        <button
          type="button"
          className="pl-app-button"
          disabled={!state.available || opening || link !== "connected"}
          onClick={() => void pad.open()}
        >
          打开虚拟手柄
        </button>
      )}
      <p role="status">{status()}</p>
      {open && (
        <dl className="pl-app-gestures" aria-label="在悬浮窗上">
          <dt>左键单击</dt>
          <dd>{mode === "pointer" ? "把鼠标交给主机" : "暂停或继续"}</dd>
          <dt>拖动</dt>
          <dd>移动悬浮窗</dd>
          <dt>右键单击</dt>
          <dd>回到初始位置</dd>
          <dt>中键单击</dt>
          <dd>关闭</dd>
        </dl>
      )}
    </section>
  );
}

interface SwitchProps<T extends string> {
  legend: string;
  value: T;
  options: readonly (readonly [T, string])[];
  disabled?: (value: T) => boolean;
  onChange: (value: T) => void;
}

/** 几选一，排成一行。 */
function Switch<T extends string>({ legend, value, options, disabled, onChange }: SwitchProps<T>) {
  const name = useId();
  return (
    <fieldset className="pl-app-switch">
      <legend>{legend}</legend>
      <div>
        {options.map(([option, label]) => (
          <label key={option}>
            <input
              type="radio"
              name={name}
              checked={option === value}
              disabled={disabled?.(option)}
              onChange={() => onChange(option)}
            />
            {label}
          </label>
        ))}
      </div>
    </fieldset>
  );
}
