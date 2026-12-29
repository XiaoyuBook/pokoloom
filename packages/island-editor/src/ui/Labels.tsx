import { type ReactNode, useEffect, useMemo, useRef } from "react";
import { type EditorSession, type Vec3, landmarks, vec } from "../core";
import type { IslandView } from "../render/IslandView";
import { Icon, Numeral } from "../paper";
import { useSession } from "./useSession";

interface Props {
  session: EditorSession;
  view: IslandView;
}

/** 钉在三维位置上的一小块界面，跟着镜头移动。 */
export function Pin({
  view,
  at,
  toward,
  weight,
  className,
  children,
}: {
  view: IslandView;
  /** 箭头可以给几处，用第一个没被挡住的。 */
  at: Vec3 | readonly Vec3[];
  toward?: Vec3;
  weight?: number;
  className?: string;
  children: ReactNode;
}) {
  const ref = useRef<HTMLDivElement>(null);
  // 位置每次都是新算的，数值变了才重新钉。
  const where = JSON.stringify([at, toward]);
  useEffect(() => {
    const [spots, target] = JSON.parse(where) as [Vec3 | readonly Vec3[], Vec3 | null];
    return view.pin(ref.current!, spots, target ?? undefined, weight);
  }, [view, where, weight]);
  return (
    <div ref={ref} className={className ? `pl-pin ${className}` : "pl-pin"}>
      {children}
    </div>
  );
}

/** 俯瞰时的地名，以及建过东西的地方。点一下就过去。 */
export function PlaceLabels({
  session,
  view,
  onVisit,
}: Props & { onVisit: (x: number, z: number) => void }) {
  const plan = useSession(session, (s) => s.plan);
  const revision = useSession(session, (s) => s.revision);
  // revision 变了说明 plan 的内容变了。
  const marks = useMemo(() => landmarks(plan), [plan, revision]);
  const unhint = useRef<(() => void) | null>(null);
  useEffect(() => () => unhint.current?.(), []);

  const point = (x: number, z: number) => {
    unhint.current?.();
    unhint.current = view.hint(x, z);
  };
  const leave = () => {
    unhint.current?.();
    unhint.current = null;
  };
  return (
    <>
      {marks.map(({ name, at, count }) => (
        <Pin key={name ?? `${at.x},${at.z}`} view={view} at={at} weight={count > 0 ? 1 : 0}>
          <button
            type="button"
            className="pl-place"
            title={count > 0 ? "去这里继续建造" : "去这里建造"}
            aria-label={count > 0 ? `${name ?? "这里"}，规划了 ${count} 个物件` : undefined}
            onPointerEnter={() => point(at.x, at.z)}
            onPointerLeave={leave}
            onFocus={() => point(at.x, at.z)}
            onBlur={leave}
            onClick={() => onVisit(at.x, at.z)}
          >
            {name && <span className="pl-place-name pl-printed">{name}</span>}
            {count > 0 && (
              <span className="pl-stamp pl-built">
                <span className="pl-face" data-tone="blue">
                  <Numeral size={17}>{count.toLocaleString("en")}</Numeral>
                </span>
              </span>
            )}
          </button>
        </Pin>
      ))}
    </>
  );
}

/** 每次挪动半块地，两边都看得到刚才建的东西。 */
const HOP = 16;

/** 箭头平时在一条边的正中。那里被别的东西挡住时沿着边挪开，单位是格。 */
const SLIDE = [0, 4, -4, 8, -8, 12, -12];

/** 地块四边的箭头，挪到旁边继续建。 */
export function PlotArrows({ session, view }: Props) {
  const plot = useSession(session, (s) => s.plot);
  const plan = useSession(session, (s) => s.plan);
  if (!plot || !session.hasOverview) return null;
  const { min, size } = plan.bounds;
  const [cx, cz] = [plot.x + plot.width / 2, plot.z + plot.depth / 2];
  const sides = [
    { dx: 0, dz: -1, room: plot.z > min.z, name: "北" },
    { dx: 1, dz: 0, room: plot.x + plot.width < min.x + size.x, name: "东" },
    { dx: 0, dz: 1, room: plot.z + plot.depth < min.z + size.z, name: "南" },
    { dx: -1, dz: 0, room: plot.x > min.x, name: "西" },
  ];
  return (
    <>
      {sides.map(({ dx, dz, room, name }) => {
        if (!room) return null;
        const spots = SLIDE.map((along) => {
          const x = cx + dx * (plot.width / 2 + 2.2) + dz * along;
          const z = cz + dz * (plot.depth / 2 + 2.2) + dx * along;
          return vec(x, view.surfaceAt(Math.floor(x), Math.floor(z)) + 0.6, z);
        });
        const { x, y, z } = spots[0]!;
        return (
          <Pin key={name} view={view} at={spots} toward={vec(x + dx * 3, y, z + dz * 3)}>
            <button
              type="button"
              className="pl-hop pl-printed"
              aria-label={`挪到${name}边`}
              title="挪到这边继续建"
              onClick={() => session.shiftPlot(dx * HOP, dz * HOP)}
            >
              <Icon name="forward" size={30} />
            </button>
          </Pin>
        );
      })}
    </>
  );
}

/** 放不下的原因，写在预览旁边。松手之前要一直读得到。 */
export function ProblemBubble({ session, view }: Props) {
  const preview = useSession(session, (s) => s.preview);
  const problem = preview?.problems[0];
  if (!preview || !problem) return null;
  const { min, size } = preview.box;
  return (
    <Pin view={view} at={vec(min.x + size.x / 2, min.y + size.y + 0.4, min.z + size.z / 2)} weight={Infinity}>
      <p className="pl-problem">{problem.message}</p>
    </Pin>
  );
}
