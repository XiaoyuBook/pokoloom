import { type RefObject, useState } from "react";
import { type EditorSession, Plan, messageOf, vec } from "../core";
import type { AssetPack } from "../render/packLoader";
import { Icon } from "./Icon";
import { useSession } from "./useSession";

export function SelectionPanel({ session }: { session: EditorSession }) {
  const selection = useSession(session, (s) => s.selection);
  const plan = useSession(session, (s) => s.plan);
  const site = useSession(session, (s) => s.site);
  useSession(session, (s) => s.revision);
  if (selection.size === 0) return null;
  const only = selection.size === 1 ? plan.pieces.get([...selection][0]!) : undefined;
  const placeable = only && plan.catalog.placeables.get(only.placeableId);
  const box = only && plan.boxOf(only);
  return (
    <section className="pl-selection" aria-label="已选物件">
      <h3>{placeable ? placeable.name : `已选 ${selection.size.toLocaleString("en")} 个物件`}</h3>
      {only && box && (
        <dl className="pl-num">
          <dt>位置</dt>
          <dd>
            {only.at.x}, {only.at.y}, {only.at.z}
          </dd>
          <dt>占地</dt>
          <dd>
            宽 {box.size.x} 深 {box.size.z} 高 {box.size.y}
          </dd>
          <dt>朝向</dt>
          <dd>{only.rotation}°</dd>
          <dt>状态</dt>
          <dd>{site?.confirmed(box) ? "此处已确认有方块" : site ? "计划，现场未确认" : "计划"}</dd>
        </dl>
      )}
      <p className="pl-muted">删除只改规划，不会拆除现场的建筑。</p>
    </section>
  );
}

/** 画面下方的提示：正在预览的问题优先，其次是上一次操作的结果。 */
export function Message({ session }: { session: EditorSession }) {
  const problem = useSession(session, (s) => s.preview?.problems[0]?.message);
  const notice = useSession(session, (s) => s.notice);
  const text = problem ?? notice?.text;
  const error = problem !== undefined || notice?.tone === "error";
  return (
    <div className="pl-message-area" role="status">
      {text !== undefined && (
        <p className="pl-message" data-tone={error ? "error" : "info"}>
          {error && <strong>不能执行</strong>}
          <span>{text}</span>
          {problem === undefined && (
            <button type="button" aria-label="关闭提示" onClick={() => session.dismissNotice()}>
              <Icon name="close" />
            </button>
          )}
        </p>
      )}
    </div>
  );
}

export function StatusBar({ session }: { session: EditorSession }) {
  const plan = useSession(session, (s) => s.plan);
  const cursor = useSession(session, (s) => s.cursor);
  const preview = useSession(session, (s) => s.preview);
  const dirty = useSession(session, (s) => s.dirty);
  const hasSite = useSession(session, (s) => s.site !== null);
  useSession(session, (s) => s.revision);
  const { size } = plan.bounds;
  return (
    <footer className="pl-status pl-num">
      <span className="pl-status-cursor">
        {cursor ? `x ${cursor.x}  y ${cursor.y}  z ${cursor.z}` : "指向网格查看坐标"}
      </span>
      {preview && preview.kind !== "place" && (
        <span>
          范围 {preview.box.size.x}×{preview.box.size.z}×{preview.box.size.y}
        </span>
      )}
      <span className="pl-legend">
        <i className="pl-key pl-key-plan" />
        计划
        {hasSite ? (
          <>
            <i className="pl-key pl-key-confirmed" />
            此处已确认有方块
            <i className="pl-key pl-key-unknown" />
            未知
          </>
        ) : (
          <em>未接入现场核对</em>
        )}
      </span>
      <span className="pl-status-end">
        {plan.pieces.size.toLocaleString("en")} 个物件，范围 {size.x}×{size.z}×{size.y}
        {dirty && "，未导出"}
      </span>
    </footer>
  );
}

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
}: {
  session: EditorSession;
  dialog: RefObject<HTMLDialogElement | null>;
}) {
  const [size, setSize] = useState({ x: 24, z: 24, y: 8 });
  const [error, setError] = useState<string | null>(null);
  const { limits, catalog } = session.state.plan;
  const field = (key: "x" | "z" | "y", label: string, max: number) => (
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
  return (
    <dialog ref={dialog} className="pl-dialog" aria-label="新建规划">
      <form
        method="dialog"
        onSubmit={(e) => {
          try {
            const box = { min: vec(0, 0, 0), size: vec(size.x, size.y, size.z) };
            session.replace(new Plan(catalog, box, [], undefined, limits));
            setError(null);
          } catch (cause) {
            e.preventDefault();
            setError(messageOf(cause));
          }
        }}
      >
        <h3>新建规划</h3>
        <div className="pl-dialog-fields">
          {field("x", "宽", limits.side)}
          {field("z", "深", limits.side)}
          {field("y", "高", limits.height)}
        </div>
        <p className="pl-muted">单位为格。当前规划会被替换，可用撤销找回。</p>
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
