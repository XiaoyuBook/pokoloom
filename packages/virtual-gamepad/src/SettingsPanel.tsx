import { useEffect, useState } from "react";
import { MAX_LOCK_MS } from "./client.ts";
import {
  DEFAULT_SETTINGS,
  LEFT_ACTIONS,
  RIGHT_ACTIONS,
  actionLabel,
  bindKey,
  canBind,
  findAction,
  keyLabel,
  type GamepadSettings,
  type KeyAction,
} from "./settings.ts";

const LOCK_CHOICES = [
  [30_000, "30 秒"],
  [2 * 60_000, "2 分钟"],
  [5 * 60_000, "5 分钟"],
  [MAX_LOCK_MS, "10 分钟"],
] as const;

type Prompt =
  | { kind: "listening"; action: KeyAction }
  | { kind: "reserved"; action: KeyAction }
  | { kind: "conflict"; action: KeyAction; code: string; owner: KeyAction };

interface SettingsPanelProps {
  readonly settings: GamepadSettings;
  readonly onChange: (settings: GamepadSettings) => void;
  readonly onClose: () => void;
}

export function SettingsPanel({ settings, onChange, onClose }: SettingsPanelProps) {
  const [prompt, setPrompt] = useState<Prompt | null>(null);
  const { bindings } = settings;
  const listeningFor = prompt && prompt.kind !== "conflict" ? prompt.action : null;

  const assign = (action: KeyAction, code: string | null) => {
    onChange({ ...settings, bindings: bindKey(bindings, action, code) });
    setPrompt(null);
  };

  useEffect(() => {
    if (!listeningFor) return;
    const onKeyDown = (event: KeyboardEvent) => {
      event.preventDefault();
      event.stopPropagation();
      if (event.repeat) return;
      const { code } = event;
      const owner = findAction(bindings, code);
      if (code === "Escape" || owner === listeningFor) setPrompt(null);
      else if (!canBind(code)) setPrompt({ kind: "reserved", action: listeningFor });
      else if (owner) setPrompt({ kind: "conflict", action: listeningFor, code, owner });
      else assign(listeningFor, code);
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  });

  const group = (title: string, actions: readonly KeyAction[]) => (
    <section className="pl-bindings" aria-label={title}>
      <h3>{title}</h3>
      <ul>
        {actions.map((action) => {
          const code = bindings[action];
          const listening = listeningFor === action;
          return (
            <li key={action}>
              <span>{actionLabel(action)}</span>
              <button
                type="button"
                className="pl-binding"
                data-listening={listening || undefined}
                data-empty={code === null || undefined}
                aria-label={`${actionLabel(action)}：${code ? keyLabel(code) : "未设置"}，点击修改`}
                onClick={() => setPrompt({ kind: "listening", action })}
              >
                {listening ? "请按键" : code ? keyLabel(code) : "未设置"}
              </button>
              <button
                type="button"
                className="pl-binding-clear"
                aria-label={`清除${actionLabel(action)}的键位`}
                disabled={code === null}
                onClick={() => assign(action, null)}
              >
                ×
              </button>
            </li>
          );
        })}
      </ul>
    </section>
  );

  return (
    <div className="pl-settings">
      <div className="pl-settings-head">
        <h2>键位与操作设置</h2>
        <button
          type="button"
          className="pl-button"
          onClick={() => {
            onChange(DEFAULT_SETTINGS);
            setPrompt(null);
          }}
        >
          恢复默认
        </button>
        <button type="button" className="pl-button pl-button-primary" onClick={onClose}>
          返回手柄
        </button>
      </div>

      <div className="pl-prompt" role="status" data-kind={prompt?.kind}>
        {prompt === null && "点一个键位，再按下想用的键盘键。设置期间键盘不会控制手柄。"}
        {prompt?.kind === "listening" && `按下要用于「${actionLabel(prompt.action)}」的键，按 Esc 取消。`}
        {prompt?.kind === "reserved" &&
          "这个键留给界面操作（Tab、回车、空格、Ctrl、Alt、F1–F12 等），请换一个。按 Esc 取消。"}
        {prompt?.kind === "conflict" && (
          <>
            <span>
              {`${keyLabel(prompt.code)} 已用于「${actionLabel(prompt.owner)}」。改用后，原来的会变成未设置。`}
            </span>
            <button
              type="button"
              className="pl-button"
              autoFocus
              onClick={() => assign(prompt.action, prompt.code)}
            >
              改用于「{actionLabel(prompt.action)}」
            </button>
            <button type="button" className="pl-button" onClick={() => setPrompt(null)}>
              取消
            </button>
          </>
        )}
      </div>

      <div className="pl-options">
        <label>
          <input
            type="checkbox"
            checked={settings.keyboardEnabled}
            onChange={(event) => onChange({ ...settings, keyboardEnabled: event.target.checked })}
          />
          用键盘控制手柄
        </label>
        <label>
          锁定最长
          <select
            value={settings.lockDurationMs}
            onChange={(event) =>
              onChange({ ...settings, lockDurationMs: Number(event.target.value) })
            }
          >
            {LOCK_CHOICES.map(([value, label]) => (
              <option key={value} value={value}>{label}</option>
            ))}
          </select>
        </label>
        <label>
          鼠标模式灵敏度
          <input
            type="range"
            min={0.5}
            max={8}
            step={0.5}
            value={settings.pointerGain}
            onChange={(event) => onChange({ ...settings, pointerGain: Number(event.target.value) })}
          />
          <output>{settings.pointerGain.toFixed(1)}</output>
        </label>
      </div>

      <div className="pl-bindings-pair">
        {group("左手柄", LEFT_ACTIONS)}
        {group("右手柄", RIGHT_ACTIONS)}
      </div>
    </div>
  );
}
