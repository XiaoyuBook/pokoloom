import { useEffect, useState, useSyncExternalStore, type CSSProperties, type ReactNode } from "react";
import type { ControllerButton, ControlMode, HeldInput, StickSide } from "./client.ts";
import { Face } from "./Drawing.tsx";
import { HALF, HALVES, JOIN, STICK, outline, type KeyShape, type PrintedKey } from "./layout.ts";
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
  useEscape(prompt?.kind === "conflict", () => setPrompt(null));
  // 换到另一种模式，正在问的事就不算数了。
  useEffect(() => setPrompt(null), [mode]);

  const reset = () => {
    const { keys, mouse, middleDrag, gain } = DEFAULT_SETTINGS;
    const pointer = mode === "pointer" ? { mouse, middleDrag, gain } : {};
    onChange({ ...settings, keys: { ...settings.keys, [mode]: keys[mode] }, ...pointer });
    setPrompt({ kind: "reset", before: settings });
  };

  return (
    <div className="pl-map" data-mode={mode}>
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
    <dl className="pl-map-fixed" aria-label="固定的键">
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

/** 正在问用户时，Esc 只收回这个问题，不会连外面的信纸一起收走。 */
function useEscape(asking: boolean, onEscape: () => void): void {
  useEffect(() => {
    if (!asking) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      onEscape();
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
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
      <div className="pl-map-answers">
        {prompt?.kind === "conflict" && (
          <button
            type="button"
            className="pl-button"
            data-primary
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
  /** 标签上写什么。没有设键位、但由鼠标来按的，写出是鼠标的哪个键。 */
  const written = (action: Action): string | undefined => {
    const code = bindings[action];
    if (code !== null) return keyLabel(code);
    const input = MOUSE_INPUTS.find((input) => mouse?.[input] === action);
    return input && MOUSE_LABELS[input];
  };
  const bind = (action: Action, spot: Spot, button?: ControllerButton) => {
    const lacking = button !== undefined && buttons !== undefined && !buttons.includes(button);
    return (
      <Binding
        key={action}
        action={action}
        spot={spot}
        text={written(action)}
        empty={bindings[action] === null}
        on={isHeld(held, action)}
        chosen={chosen === action}
        lacking={lacking ? (missing ?? "当前设备没有这个键") : undefined}
        onChoose={onChoose}
      />
    );
  };
  const half = (side: StickSide, left: number) => {
    const { keys, stick } = HALVES[side];
    const [x, y] = [left + stick.x, stick.y];
    const { reach } = STICK;
    // 摇杆帽上的标签不止一个字时会盖住左右两枚，它们就往外让。
    const aside = (written(stick.press)?.length ?? 0) > 1 ? STICK.aside : 0;
    return (
      <div role="group" aria-label={side === "left" ? "左手柄" : "右手柄"}>
        {keys.map(({ button, face: [dx, dy, size], ...key }) =>
          bind(
            button,
            { ...key, x: left + key.x, shape: outline(key), face: <Face button={button} x={dx} y={dy} size={size} /> },
            button,
          ),
        )}
        {STICK_PUSHES.map(({ direction, dx, dy, grow }) =>
          bind(`${side}Stick${direction}`, {
            x: x + dx * reach, y: y + dy * reach, w: 34, h: 34, r: [0, 0, 0, 0], shape: quarter(dx, dy), tag: [dx * aside, 0], grow,
          }),
        )}
        {bind(stick.press, { ...KNOB, x, y, shape: outline(KNOB), tag: [0, 0] }, stick.press)}
      </div>
    );
  };
  return (
    <div className="pl-map-board">
      <svg className="pl-map-drawing" viewBox={`0 0 ${JOIN + HALF.width} ${HALF.height}`} aria-hidden="true">
        {(["left", "right"] as const).map((side) => {
          const { body, rail, stick } = HALVES[side];
          return (
            <g key={side} transform={side === "right" ? `translate(${JOIN} 0)` : undefined}>
              <path className="pl-map-body" d={rail} />
              <path className="pl-map-body" d={body} />
              <circle className="pl-map-ring" cx={stick.x} cy={stick.y} r={STICK.ring} />
            </g>
          );
        })}
      </svg>
      {half("left", 0)}
      {half("right", JOIN)}
    </div>
  );
}

/** 摇杆帽。 */
const KNOB = { w: STICK.cap * 2, h: STICK.cap * 2, r: [STICK.cap, STICK.cap, STICK.cap, STICK.cap] } as const;
const STICK_PUSHES = [
  { direction: "Up", dx: 0, dy: -1, grow: undefined },
  { direction: "Left", dx: -1, dy: 0, grow: "left" },
  { direction: "Right", dx: 1, dy: 0, grow: "right" },
  { direction: "Down", dx: 0, dy: 1, grow: undefined },
] as const;

/** 摇杆外圈和帽子之间朝着一边的四分之一圈，原点是这一边的键的中心。 */
function quarter(dx: number, dy: number): string {
  const { cap, reach } = STICK;
  // 亮起来时要露出外圈的线。
  const ring = STICK.ring - 1.6;
  const at = (radius: number, turn: number) => {
    const angle = Math.atan2(dy, dx) + (turn * Math.PI) / 4;
    return [Math.cos(angle) * radius - dx * reach, Math.sin(angle) * radius - dy * reach].map((v) => v.toFixed(2)).join(" ");
  };
  return `M${at(ring, -1)}A${ring} ${ring} 0 0 1 ${at(ring, 1)}L${at(cap, 1)}A${cap} ${cap} 0 0 0 ${at(cap, -1)}Z`;
}

function isHeld(held: HeldInput | null, action: Action): boolean {
  if (!held) return false;
  const match = /^(left|right)Stick(Up|Down|Left|Right)$/.exec(action);
  if (!match) return held.buttons.includes(action as ControllerButton);
  const { x, y } = held.sticks[match[1] as StickSide];
  return { Up: y > 0, Down: y < 0, Left: x < 0, Right: x > 0 }[match[2] as "Up" | "Down" | "Left" | "Right"];
}

/** 图上的一处：印好的外形和字，以及标签贴在哪里。 */
interface Spot extends KeyShape {
  /** 外形，原点是中心。 */
  readonly shape: string;
  /** 摇杆的四个方向靠位置分辨，不用再印字。 */
  readonly face?: ReactNode;
  readonly tag: PrintedKey["tag"];
  readonly grow?: PrintedKey["grow"] | undefined;
}
interface BindingProps {
  readonly action: Action;
  readonly spot: Spot;
  /** 标签上写的。 */
  readonly text: string | undefined;
  /** 没有设键盘上的键。 */
  readonly empty: boolean;
  readonly on: boolean;
  readonly chosen: boolean;
  /** 设备没有这个键的原因。 */
  readonly lacking: string | undefined;
  readonly onChoose: (action: Action) => void;
}

function Binding({ action, spot, text, empty, on, chosen, lacking, onChoose }: BindingProps) {
  const { x, y, w, h, r, shape, face, tag, grow } = spot;
  const label = actionLabel(action);
  const style = {
    "--x": x - w / 2, "--y": y - h / 2, "--w": w, "--h": h, "--tag-x": tag[0], "--tag-y": tag[1],
    borderRadius: r.map((radius) => `calc(${radius} * var(--u))`).join(" "),
  } as CSSProperties;
  return (
    <button
      type="button"
      className="pl-bind"
      style={style}
      data-on={on || undefined}
      data-chosen={chosen || undefined}
      data-empty={empty || undefined}
      data-long={(text && text.length > 2) || undefined}
      data-grow={grow}
      disabled={lacking !== undefined}
      aria-label={lacking ? `${label}：不可用` : `${label}：${text ?? "未设置"}，点击修改`}
      title={lacking ?? label}
      onClick={() => onChoose(action)}
    >
      <svg viewBox={`${-w / 2} ${-h / 2} ${w} ${h}`} aria-hidden="true">
        <path className={action.includes("Stick") ? "pl-map-push" : "pl-map-key"} d={shape} />
        {face}
      </svg>
      {!lacking && <kbd>{chosen ? "…" : text}</kbd>}
    </button>
  );
}
