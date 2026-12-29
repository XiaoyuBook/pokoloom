import { useEffect, useState, useSyncExternalStore, type CSSProperties, type ReactNode } from "react";
import type { ControllerButton, ControlMode, HeldInput, StickSide } from "./client.ts";
import { Face } from "./Drawing.tsx";
import { HALF, HALVES, JOIN, STICK_RADIUS } from "./layout.ts";
import { MouseMap } from "./MouseMap.tsx";
import type { GamepadSession } from "./session.ts";
import {
  DEFAULT_SETTINGS,
  MOUSE_INPUTS,
  MOUSE_LABELS,
  actionLabel,
  bindKey,
  canBind,
  findAction,
  keyLabel,
  type Action,
  type KeyBindings,
  type MouseBindings,
  type PadSettings,
} from "./settings.ts";

export interface KeyMapProps {
  /** 用来显示设备正在收到的键，以及设备没有哪些键。 */
  readonly session: GamepadSession;
  /** 要改哪种模式的键位。 */
  readonly mode: ControlMode;
  readonly settings: PadSettings;
  readonly onChange: (settings: PadSettings) => void;
  /** 开始和结束等待按键。等待期间键盘要归电脑，否则这里收不到。 */
  readonly onRecording?: (recording: boolean) => void;
}

type Prompt =
  | { readonly kind: "listening" | "refused"; readonly action: Action }
  | { readonly kind: "conflict"; readonly action: Action; readonly code: string; readonly owner: Action }
  /** 恢复默认之前的设置，可以撤销。 */
  | { readonly kind: "reset"; readonly before: PadSettings };

/** 键位图：点手柄上的键，再按电脑上要用的键。用鼠标时另有鼠标的图。 */
export function KeyMap({ session, mode, settings, onChange, onRecording }: KeyMapProps) {
  const view = useSyncExternalStore(session.subscribe, session.getView);
  const [prompt, setPrompt] = useState<Prompt | null>(null);
  const bindings = settings.keys[mode];
  const recording = prompt?.kind === "listening" || prompt?.kind === "refused";
  const capabilities = view.controller.device?.capabilities;

  const bind = (action: Action, code: string | null) => {
    onChange({ ...settings, keys: { ...settings.keys, [mode]: bindKey(bindings, action, code) } });
    setPrompt(null);
  };
  useEffect(() => {
    if (!recording) return;
    onRecording?.(true);
    return () => onRecording?.(false);
  }, [recording, onRecording]);
  useRecorder(recording ? prompt.action : null, bindings, setPrompt, bind);
  // 换到另一种模式，正在问的事就不算数了。
  useEffect(() => setPrompt(null), [mode]);

  const reset = () => {
    const { keys, mouse, middleDrag, gain } = DEFAULT_SETTINGS;
    const pointer = mode === "pointer" ? { mouse, middleDrag, gain } : {};
    onChange({ ...settings, keys: { ...settings.keys, [mode]: keys[mode] }, ...pointer });
    setPrompt({ kind: "reset", before: settings });
  };

  return (
    <div className="pl-map">
      <PromptBar prompt={prompt} bindings={bindings} onCancel={() => setPrompt(null)} onBind={bind}>
        {prompt?.kind === "reset" ? (
          <button type="button" className="pl-button" onClick={() => (onChange(prompt.before), setPrompt(null))}>
            撤销
          </button>
        ) : (
          prompt === null && <button type="button" className="pl-button" onClick={reset}>恢复默认</button>
        )}
      </PromptBar>
      <div className="pl-map-parts">
        <Board
          session={session}
          bindings={bindings}
          mouse={mode === "pointer" ? settings.mouse : null}
          buttons={capabilities?.buttons}
          missing={capabilities?.unsupportedReason}
          chosen={prompt && prompt.kind !== "reset" ? prompt.action : null}
          onChoose={(action) => setPrompt({ kind: "listening", action })}
        />
        <div className="pl-map-side">
          {mode === "pointer" && (
            <MouseMap settings={settings} onChange={onChange} buttons={capabilities?.buttons} />
          )}
          <FixedKeys pointer={mode === "pointer"} />
        </div>
      </div>
    </div>
  );
}

/** 不能改的键。 */
function FixedKeys({ pointer }: { pointer: boolean }) {
  return (
    <dl className="pl-fixed" aria-label="固定的键">
      {pointer && (
        <>
          <dt><kbd>Tab</kbd></dt>
          <dd>交出鼠标，再按一次取回</dd>
        </>
      )}
      <dt><kbd>Esc</kbd></dt>
      <dd>松开全部按键，关闭虚拟手柄，{pointer ? "键盘和鼠标都" : "键盘"}还给电脑</dd>
      <dt>按住 <kbd>Esc</kbd></dt>
      <dd>满一秒急停</dd>
    </dl>
  );
}

/** 等用户按下要用的键。Esc 取消。 */
function useRecorder(
  action: Action | null,
  bindings: KeyBindings,
  setPrompt: (prompt: Prompt | null) => void,
  bind: (action: Action, code: string) => void,
): void {
  useEffect(() => {
    if (action === null) return;
    const onKeyDown = (event: KeyboardEvent) => {
      event.preventDefault();
      event.stopPropagation();
      if (event.repeat) return;
      const { code } = event;
      const owner = findAction(bindings, code);
      if (code === "Escape" || owner === action) setPrompt(null);
      else if (!canBind(code)) setPrompt({ kind: "refused", action });
      else if (owner) setPrompt({ kind: "conflict", action, code, owner });
      else bind(action, code);
    };
    const cancel = () => setPrompt(null);
    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("blur", cancel);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("blur", cancel);
    };
  });
}

interface PromptBarProps {
  readonly prompt: Prompt | null;
  readonly bindings: KeyBindings;
  readonly onCancel: () => void;
  readonly onBind: (action: Action, code: string | null) => void;
  readonly children: ReactNode;
}

function PromptBar({ prompt, bindings, onCancel, onBind, children }: PromptBarProps) {
  const text = () => {
    if (prompt === null) return "点手柄上的键，再按电脑键盘上要用的键。";
    if (prompt.kind === "reset") return "已恢复默认键位。";
    const target = `「${actionLabel(prompt.action)}」`;
    if (prompt.kind === "refused") return `这个键要留给电脑，或用来取回键盘和鼠标。请给${target}换一个。`;
    if (prompt.kind === "conflict") {
      return `${keyLabel(prompt.code)} 正用来按「${actionLabel(prompt.owner)}」。改给${target}后，那里就空着了。`;
    }
    const code = bindings[prompt.action];
    return `请按下给${target}用的键。${code ? `现在是 ${keyLabel(code)}，按 Esc 不改。` : "按 Esc 取消。"}`;
  };
  return (
    <div className="pl-map-prompt" data-kind={prompt?.kind}>
      <p role="status">{text()}</p>
      {prompt?.kind === "conflict" && (
        <button
          type="button"
          className="pl-button pl-button-primary"
          autoFocus
          onClick={() => onBind(prompt.action, prompt.code)}
        >
          改给「{actionLabel(prompt.action)}」
        </button>
      )}
      {prompt?.kind === "listening" && bindings[prompt.action] !== null && (
        <button type="button" className="pl-button" onClick={() => onBind(prompt.action, null)}>
          清除
        </button>
      )}
      {prompt && prompt.kind !== "reset" && (
        <button type="button" className="pl-button" onClick={onCancel}>取消</button>
      )}
      {children}
    </div>
  );
}

// ---- 手柄图 ----

interface BoardProps {
  readonly session: GamepadSession;
  readonly bindings: KeyBindings;
  /** 不用鼠标时为 null。 */
  readonly mouse: MouseBindings | null;
  readonly buttons: readonly ControllerButton[] | undefined;
  readonly missing: string | undefined;
  /** 正在改的那一个。 */
  readonly chosen: Action | null;
  readonly onChoose: (action: Action) => void;
}

function Board({ session, bindings, mouse, buttons, missing, chosen, onChoose }: BoardProps) {
  const held = useSyncExternalStore(session.subscribeHeld, session.getHeld);
  const bind = (action: Action, shape: Shape, face?: ControllerButton) => {
    const lacking = face !== undefined && buttons !== undefined && !buttons.includes(face);
    const input = MOUSE_INPUTS.find((input) => mouse?.[input] === action);
    return (
      <Binding
        key={action}
        action={action}
        shape={shape}
        face={face}
        code={bindings[action]}
        mouse={input && MOUSE_LABELS[input]}
        on={isHeld(held, action)}
        chosen={chosen === action}
        lacking={lacking ? (missing ?? "当前设备没有这个键") : undefined}
        onChoose={onChoose}
      />
    );
  };
  const half = (side: StickSide, left: number) => {
    const { keys, stick } = HALVES[side];
    const near = (dx: number, dy: number, d: number): Shape => ({
      x: left + stick.x + dx, y: stick.y + dy, w: d, h: d, r: [d / 2, d / 2, d / 2, d / 2],
    });
    return (
      <div role="group" aria-label={side === "left" ? "左手柄" : "右手柄"}>
        {keys.map((key) => bind(key.button, { ...key, x: left + key.x }, key.button))}
        {STICK_KEYS.map(({ direction, dx, dy }) => bind(`${side}Stick${direction}`, near(dx, dy, 30)))}
        {bind(stick.press, near(0, 0, 34), stick.press)}
      </div>
    );
  };
  return (
    <div className="pl-board">
      <svg viewBox={`0 0 ${JOIN + HALF.width} ${HALF.height}`} aria-hidden="true">
        {(["left", "right"] as const).map((side) => {
          const { body, rail, stick } = HALVES[side];
          return (
            <g key={side} transform={side === "right" ? `translate(${JOIN} 0)` : undefined}>
              <path className="pl-body" d={`${rail}${body}`} />
              <circle className="pl-well" cx={stick.x} cy={stick.y} r={STICK_RADIUS} />
            </g>
          );
        })}
      </svg>
      {half("left", 0)}
      {half("right", JOIN)}
    </div>
  );
}

const STICK_KEYS = [
  { direction: "Up", dx: 0, dy: -34 },
  { direction: "Left", dx: -34, dy: 0 },
  { direction: "Right", dx: 34, dy: 0 },
  { direction: "Down", dx: 0, dy: 34 },
] as const;

function isHeld(held: HeldInput | null, action: Action): boolean {
  if (!held) return false;
  const match = /^(left|right)Stick(Up|Down|Left|Right)$/.exec(action);
  if (!match) return held.buttons.includes(action as ControllerButton);
  const { x, y } = held.sticks[match[1] as StickSide];
  return { Up: y > 0, Down: y < 0, Left: x < 0, Right: x > 0 }[match[2] as "Up" | "Down" | "Left" | "Right"];
}

interface Shape {
  readonly x: number;
  readonly y: number;
  readonly w: number;
  readonly h: number;
  readonly r: readonly [number, number, number, number];
}
interface BindingProps {
  readonly action: Action;
  readonly shape: Shape;
  /** 摇杆的四个方向靠位置分辨，不用再印字。 */
  readonly face: ControllerButton | undefined;
  readonly code: string | null;
  /** 也由鼠标的这个键来按。 */
  readonly mouse: string | undefined;
  readonly on: boolean;
  readonly chosen: boolean;
  /** 设备没有这个键的原因。 */
  readonly lacking: string | undefined;
  readonly onChoose: (action: Action) => void;
}

function Binding({ action, shape: { x, y, w, h, r }, face, code, mouse, on, chosen, lacking, onChoose }: BindingProps) {
  const label = actionLabel(action);
  // 没有设键位、但由鼠标来按的，写出是鼠标的哪个键。
  const key = code === null ? mouse : keyLabel(code);
  const style = {
    "--x": x - w / 2, "--y": y - h / 2, "--w": w, "--h": h,
    borderRadius: r.map((radius) => `calc(${radius} * var(--u))`).join(" "),
  } as CSSProperties;
  return (
    <button
      type="button"
      className="pl-bind"
      style={style}
      data-on={on || undefined}
      data-chosen={chosen || undefined}
      data-empty={code === null || undefined}
      data-long={(key && key.length > 2) || undefined}
      data-wide={w > h * 2 || undefined}
      disabled={lacking !== undefined}
      aria-label={lacking ? `${label}：不可用` : `${label}：${key ?? "未设置"}，点击修改`}
      title={lacking ?? label}
      onClick={() => onChoose(action)}
    >
      {face && face !== "ls" && face !== "rs" && (
        <svg viewBox="-14 -12 28 24" aria-hidden="true">
          <Face button={face} />
        </svg>
      )}
      {!lacking && <kbd>{chosen ? "…" : key}</kbd>}
    </button>
  );
}
