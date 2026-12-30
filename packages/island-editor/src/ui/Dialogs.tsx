import { type RefObject, useState } from "react";
import { type EditorSession, type Field, Plan, messageOf, planOn, vec } from "../core";
import type { AssetPack } from "../render/packLoader";
import { useSession } from "./useSession";

export function PackReport({
  pack,
  session,
  onClose,
}: {
  pack: AssetPack;
  session: EditorSession;
  onClose: () => void;
}) {
  const catalog = useSession(session, (s) => s.plan.catalog);
  if (pack.issues.length === 0) return null;
  const names = new Map([...catalog.placeables.values()].map((p) => [p.assetKey, p.name]));
  return (
    <details className="pl-pack-report" open>
      <summary>
        素材包「{pack.name}」有 {pack.issues.length} 项不可用，已改用默认外观
      </summary>
      <ul>
        {pack.issues.map((issue, i) => (
          <li key={i}>
            <b>{names.get(issue.assetKey) ?? issue.assetKey}</b> {issue.message}
          </li>
        ))}
      </ul>
      <button type="button" className="pl-button" onClick={onClose}>
        知道了
      </button>
    </details>
  );
}

export function NewPlanDialog({
  session,
  dialog,
  onClose,
  onCreate,
  land,
}: {
  session: EditorSession;
  dialog: RefObject<HTMLDialogElement | null>;
  onClose?: (() => void) | undefined;
  /** 宿主接管新建。不传时在当前会话里替换。 */
  onCreate?: ((plan: Plan) => void) | undefined;
  /** 现在用的岛。不传时用示意小岛。 */
  land?: Field | undefined;
}) {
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
      <input type="radio" name="ground" checked={blank === value} onChange={() => setBlank(value)} />
      <span>
        <b>{label}</b>
        {text}
      </span>
    </label>
  );
  return (
    <dialog ref={dialog} className="pl-dialog" aria-label="新建规划" onClose={onClose}>
      <form
        method="dialog"
        onSubmit={(e) => {
          try {
            const plan = create();
            if (onCreate) onCreate(plan);
            else {
              session.replace(plan);
              if (land && plan.terrain === land.terrain) session.setSite(land.site);
            }
            setError(null);
          } catch (cause) {
            e.preventDefault();
            setError(messageOf(cause));
          }
        }}
      >
        <h3>新建规划</h3>
        <fieldset className="pl-choices">
          <legend>建在哪里</legend>
          {land
            ? ground(false, land.name, "初始地形，加上你自己扫描和改正过的地方")
            : ground(false, "示意小岛", "有草地、沙滩、树林和石山，地形只作参考")}
          {ground(true, "空白平台", "一块平地，大小自己定")}
        </fieldset>
        {blank && (
          <div className="pl-dialog-fields">
            {field("x", "宽（格）", limits.side)}
            {field("y", "高（格）", limits.height)}
            {field("z", "深（格）", limits.side)}
          </div>
        )}
        <p className="pl-muted">
          当前规划会被替换，{onCreate ? "有未保存的改动时会先询问" : "可用撤销找回"}。
        </p>
        {error && <p role="alert">{error}</p>}
        <div className="pl-dialog-actions">
          <button type="button" className="pl-button" onClick={() => dialog.current?.close()}>
            取消
          </button>
          <button type="submit" className="pl-button pl-primary">
            新建
          </button>
        </div>
      </form>
    </dialog>
  );
}
