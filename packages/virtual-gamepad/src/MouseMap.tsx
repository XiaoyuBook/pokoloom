import { useId, type CSSProperties } from "react";
import type { ControllerButton } from "./client.ts";
import {
  GAIN_RANGE,
  MOUSE_LABELS,
  actionLabel,
  type Action,
  type MouseInput,
  type PadSettings,
} from "./settings.ts";

const GROUPS: readonly { readonly name: string; readonly actions: readonly Action[] }[] = [
  { name: "按键", actions: ["a", "b", "x", "y", "l", "r", "zl", "zr"] },
  { name: "方向键", actions: ["up", "down", "left", "right"] },
  { name: "摇杆", actions: [
    "ls", "leftStickUp", "leftStickDown", "leftStickLeft", "leftStickRight",
    "rs", "rightStickUp", "rightStickDown", "rightStickLeft", "rightStickRight",
  ] },
  { name: "其他", actions: ["minus", "plus", "home", "capture", "c", "leftSl", "leftSr", "rightSl", "rightSr"] },
];

/** 引线图：中间是鼠标，两边是各个键的设置，每行高 52，最多四行。`at` 是引线指到的地方。 */
const ROW = 52;
/** 选择框的中间在一行里的高度，引线从这里出发。 */
const LEAD = 35;
const FIGURE = { width: 152, height: ROW * 4 } as const;
const ROWS: Record<"left" | "right", readonly { readonly input: MouseInput; readonly at: readonly [number, number] }[]> = {
  left: [
    { input: "left", at: [58, 46] },
    { input: "forward", at: [43, 108] },
    { input: "back", at: [43, 136] },
  ],
  right: [
    { input: "right", at: [96, 38] },
    { input: "wheelUp", at: [76, 44] },
    { input: "middle", at: [76, 59] },
    { input: "wheelDown", at: [76, 74] },
  ],
};

interface MouseMapProps {
  readonly settings: PadSettings;
  readonly onChange: (settings: PadSettings) => void;
  /** 设备有哪些按键，没有的不能选。 */
  readonly buttons: readonly ControllerButton[] | undefined;
}

export function MouseMap({ settings, onChange, buttons }: MouseMapProps) {
  const id = useId();
  const { mouse, middleDrag, gain } = settings;
  // 滑块宽 14，停在两端时中心离边 7。
  const passed = (gain - GAIN_RANGE[0]) / (GAIN_RANGE[1] - GAIN_RANGE[0]);
  const lacks = (action: Action) =>
    buttons !== undefined && !action.includes("Stick") && !buttons.includes(action as ControllerButton);

  const field = (input: MouseInput) => (
    <label key={input} className="pl-mouse-field">
      <span>{MOUSE_LABELS[input]}{input === "middle" && middleDrag && "单击"}</span>
      <select
        value={mouse[input] ?? ""}
        data-empty={mouse[input] === null || undefined}
        onChange={(event) => {
          const action = (event.currentTarget.value || null) as Action | null;
          onChange({ ...settings, mouse: { ...mouse, [input]: action } });
        }}
      >
        <option value="">未设置</option>
        {GROUPS.map(({ name, actions }) => (
          <optgroup key={name} label={name}>
            {actions.map((action) => (
              <option key={action} value={action} disabled={lacks(action)}>{actionLabel(action)}</option>
            ))}
          </optgroup>
        ))}
      </select>
    </label>
  );

  return (
    <section className="pl-mouse" aria-label="鼠标">
      <div className="pl-mouse-figure">
        <div>{ROWS.left.map(({ input }) => field(input))}</div>
        <svg viewBox={`0 0 ${FIGURE.width} ${FIGURE.height}`} aria-hidden="true">
          <rect className="pl-map-body" x="44" y="16" width="64" height="172" rx="32" />
          <path className="pl-mouse-seam" d="M44 94H108M76 16V38M76 80V94" />
          <rect className="pl-mouse-part" x="70" y="38" width="12" height="42" rx="6" />
          <rect className="pl-mouse-part" x="40" y="98" width="7" height="22" rx="3" />
          <rect className="pl-mouse-part" x="40" y="125" width="7" height="22" rx="3" />
          {(["left", "right"] as const).map((side) =>
            ROWS[side].map(({ input, at: [x, y] }, row) => {
              const [edge, bend] = side === "left" ? [0, 24] : [FIGURE.width, 126];
              return (
                <g key={input} className="pl-mouse-lead">
                  <path d={`M${edge} ${ROW * row + LEAD}H${bend}L${x} ${y}`} />
                  <circle cx={x} cy={y} r="2.5" />
                </g>
              );
            }),
          )}
        </svg>
        <div>{ROWS.right.map(({ input }) => field(input))}</div>
      </div>
      <label className="pl-mouse-check">
        <input
          type="checkbox"
          checked={middleDrag}
          onChange={(event) => onChange({ ...settings, middleDrag: event.currentTarget.checked })}
        />
        按住中键拖动时推右摇杆，用来转视角
      </label>
      <div className="pl-mouse-gain">
        <label htmlFor={id}>指针速度</label>
        <input
          id={id}
          type="range"
          min={GAIN_RANGE[0]}
          max={GAIN_RANGE[1]}
          step="0.25"
          value={gain}
          style={{ "--at": `calc(${passed} * (100% - 14px) + 7px)` } as CSSProperties}
          onChange={(event) => onChange({ ...settings, gain: event.currentTarget.valueAsNumber })}
        />
        <output htmlFor={id}>{gain} 倍</output>
      </div>
    </section>
  );
}
