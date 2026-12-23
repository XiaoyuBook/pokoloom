import type { KeyboardEvent, PointerEvent } from "react";
import type { EditorSession, LayerView } from "../core";
import { useSession } from "./useSession";

const VIEWS: [LayerView, string, string][] = [
  ["all", "全部", "显示所有层"],
  ["below", "至本层", "隐藏当前层以上的物件"],
  ["only", "仅本层", "只显示经过当前层的物件"],
];

/** 高度标尺：一格一层，横条长度是该层已规划的占地比例。 */
export function LayerStaff({ session }: { session: EditorSession }) {
  const plan = useSession(session, (s) => s.plan);
  const layer = useSession(session, (s) => s.layer);
  const view = useSession(session, (s) => s.view);
  useSession(session, (s) => s.revision);
  const { min, size } = plan.bounds;
  const area = size.x * size.z;
  const step = [1, 2, 5, 10, 20].find((s) => size.y / s <= 16) ?? 50;

  const fromPointer = (e: PointerEvent<HTMLDivElement>) => {
    const r = e.currentTarget.getBoundingClientRect();
    const up = 1 - (e.clientY - r.top) / r.height;
    session.setLayer(min.y + Math.min(size.y - 1, Math.max(0, Math.floor(up * size.y))));
  };
  const onKeyDown = (e: KeyboardEvent) => {
    const target = {
      ArrowUp: layer + 1,
      ArrowDown: layer - 1,
      Home: min.y,
      End: min.y + size.y - 1,
    }[e.key];
    if (target === undefined) return;
    e.preventDefault();
    e.stopPropagation();
    session.setLayer(target);
  };

  return (
    <aside className="pl-staff" aria-label="高度层">
      <output className="pl-staff-now pl-num">
        <small>第</small>
        {layer}
        <small>层</small>
      </output>
      <div
        className="pl-staff-rod"
        role="slider"
        tabIndex={0}
        aria-label="当前工作层"
        aria-orientation="vertical"
        aria-valuemin={min.y}
        aria-valuemax={min.y + size.y - 1}
        aria-valuenow={layer}
        aria-valuetext={`第 ${layer} 层，已规划 ${plan.layerCounts[layer - min.y]} 格`}
        onKeyDown={onKeyDown}
        onPointerDown={(e) => {
          e.currentTarget.setPointerCapture(e.pointerId);
          fromPointer(e);
        }}
        onPointerMove={(e) => {
          if (e.buttons & 1) fromPointer(e);
        }}
      >
        {plan.layerCounts.map((count, i) => {
          const y = min.y + i;
          const share = count === 0 ? 0 : Math.max(6, (count / area) * 100);
          return (
            <span key={y} className="pl-staff-layer" data-current={y === layer || undefined}>
              <i style={{ width: `${share}%` }} />
              {(y % step === 0 || y === layer) && <b className="pl-num">{y}</b>}
            </span>
          );
        })}
      </div>
      <div className="pl-segments" role="group" aria-label="显示范围">
        {VIEWS.map(([value, label, title]) => (
          <button
            key={value}
            type="button"
            title={title}
            aria-pressed={view === value}
            onClick={() => session.setView(value)}
          >
            {label}
          </button>
        ))}
      </div>
    </aside>
  );
}
