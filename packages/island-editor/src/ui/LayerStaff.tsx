import type { CSSProperties, KeyboardEvent, PointerEvent } from "react";
import type { EditorSession, LayerView, Snap } from "../core";
import { Icon, type IconName, Numeral } from "../paper";
import { useSession } from "./useSession";

const SNAPS: [Snap, IconName, string, string][] = [
  ["surface", "surface", "贴着放", "贴着地面或已有的物件放"],
  ["layer", "layers", "按层放", "只在选定的那一层放（PageUp、PageDown 换层）"],
];
const VIEWS: [LayerView, string, string][] = [
  ["all", "全部", "显示所有层"],
  ["below", "至本层", "切掉当前层以上的部分，看得到里面"],
  ["only", "仅本层", "只显示经过当前层的物件"],
];

/** 放在哪一层。平时贴着放，不用管层；按层放时出现高度标尺。 */
export function LayerStaff({ session }: { session: EditorSession }) {
  const snap = useSession(session, (s) => s.snap);
  return (
    <section className="pl-layers" aria-label="放置高度">
      <div className="pl-snaps" role="group" aria-label="放置方式">
        {SNAPS.map(([value, icon, label, title]) => (
          <button
            key={value}
            type="button"
            className="pl-stamp pl-flat"
            title={title}
            aria-pressed={snap === value}
            onClick={() => session.setSnap(value)}
          >
            <span className="pl-face" data-tone={snap === value ? "yellow" : undefined}>
              <Icon name={icon} />
              {label}
            </span>
          </button>
        ))}
      </div>
      {snap === "layer" && <Staff session={session} />}
    </section>
  );
}

/** 高度标尺：一格一层，横条长度是该层已规划的占地比例，黄旗指着当前层。 */
function Staff({ session }: { session: EditorSession }) {
  const plan = useSession(session, (s) => s.plan);
  const layer = useSession(session, (s) => s.layer);
  const view = useSession(session, (s) => s.view);
  useSession(session, (s) => s.revision);
  const { min, size } = plan.bounds;
  const top = min.y + size.y - 1;
  const step = [1, 2, 5, 10, 20].find((s) => size.y / s <= 8) ?? 50;
  // 大规划里一处地方只占很小一块，按最满的一层算比例才看得出多少。
  const fullest = Math.max(1, ...plan.layerCounts);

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
      End: top,
    }[e.key];
    if (target === undefined) return;
    e.preventDefault();
    e.stopPropagation();
    session.setLayer(target);
  };

  return (
    <>
      <div
        className="pl-stamp pl-flat pl-staff"
        style={{ "--pl-height": (layer - min.y + 0.5) / size.y } as CSSProperties}
      >
        <div
          className="pl-face pl-staff-rod"
          role="slider"
          tabIndex={0}
          aria-label="当前工作层"
          aria-orientation="vertical"
          aria-valuemin={min.y}
          aria-valuemax={top}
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
            const share = count === 0 ? 0 : Math.max(8, (count / fullest) * 100);
            return (
              <span key={y} className="pl-staff-layer" data-current={y === layer || undefined}>
                <i style={{ width: `${share}%` }} />
                {y % step === 0 && (
                  <small>
                    <Numeral size={9} weight={20}>
                      {y}
                    </Numeral>
                  </small>
                )}
              </span>
            );
          })}
        </div>
        <div className="pl-staff-flag">
          <button
            type="button"
            aria-label="下一层"
            title="下一层（PageDown）"
            disabled={layer === min.y}
            onClick={() => session.setLayer(layer - 1)}
          >
            <Icon name="down" size={12} />
          </button>
          <output>
            <Numeral size={12} weight={20}>
              {layer}
            </Numeral>
            层
          </output>
          <button
            type="button"
            aria-label="上一层"
            title="上一层（PageUp）"
            disabled={layer === top}
            onClick={() => session.setLayer(layer + 1)}
          >
            <Icon name="up" size={12} />
          </button>
        </div>
      </div>
      <div className="pl-stamp pl-flat pl-staff-views" role="group" aria-label="显示范围">
        <div className="pl-face">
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
      </div>
    </>
  );
}
