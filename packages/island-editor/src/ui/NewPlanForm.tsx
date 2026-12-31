import { type ReactNode, useId, useState } from "react";
import { type EditorSession, type Field, Plan, messageOf, planOn, vec } from "../core";

interface Props {
  session: EditorSession;
  /** 按下「新建」后交出新的规划。抛出的异常会写在表单里。 */
  onCreate: (plan: Plan) => void;
  onCancel: () => void;
  /** 现在用的岛。不传时用示意小岛。 */
  land?: Field | undefined;
  /** 换掉当前规划会怎样，写在按钮上面。 */
  children?: ReactNode;
}

/** 新建规划：建在现在用的岛上，或者一块自己定大小的平地上。 */
export function NewPlanForm({ session, onCreate, onCancel, land, children }: Props) {
  const name = useId();
  const [blank, setBlank] = useState(false);
  const [size, setSize] = useState({ x: 24, y: 8, z: 24 });
  const [error, setError] = useState<string | null>(null);
  const { limits, catalog } = session.state.plan;
  const create = () => {
    if (!blank) return land ? planOn(catalog, land, limits) : Plan.island(catalog, limits);
    const box = { min: vec(0, 0, 0), size: vec(size.x, size.y, size.z) };
    return new Plan(catalog, box, [], undefined, limits);
  };
  const field = (key: "x" | "y" | "z", label: string, max: number) => (
    <label>
      {label}
      <input
        className="pl-input pl-num"
        type="number"
        required
        min={1}
        max={max}
        value={size[key] || ""}
        onChange={(e) => setSize({ ...size, [key]: e.target.valueAsNumber || 0 })}
      />
    </label>
  );
  const ground = (value: boolean, label: string, text: string) => (
    <label className="pl-choice">
      <input
        type="radio"
        name={name}
        checked={blank === value}
        autoFocus={!value}
        onChange={() => setBlank(value)}
      />
      <span>
        <b>{label}</b>
        {text}
      </span>
    </label>
  );
  return (
    <form
      className="pl-new"
      aria-label="新建规划"
      onSubmit={(e) => {
        e.preventDefault();
        try {
          onCreate(create());
          setError(null);
        } catch (cause) {
          setError(messageOf(cause));
        }
      }}
    >
      <fieldset className="pl-choices">
        <legend>建在哪里</legend>
        {land
          ? ground(false, land.name, "初始地形，加上你自己扫描和改正过的地方")
          : ground(false, "示意小岛", "有草地、沙滩、树林和石山，地形只作参考")}
        {ground(true, "空白平台", "一块平地，大小自己定")}
      </fieldset>
      {blank && (
        <div className="pl-new-size">
          {field("x", "宽（格）", limits.side)}
          {field("y", "高（格）", limits.height)}
          {field("z", "深（格）", limits.side)}
        </div>
      )}
      {children && <p className="pl-muted">{children}</p>}
      {error && <p role="alert">{error}</p>}
      <div className="pl-new-actions">
        <button type="submit" className="pl-button pl-primary">
          新建
        </button>
        <button type="button" className="pl-button" onClick={onCancel}>
          取消
        </button>
      </div>
    </form>
  );
}
