import { type ReactNode, useEffect, useMemo, useRef } from "react";
import { type EditorSession, type Vec3, landmarks, vec } from "../core";
import type { IslandView } from "../render/IslandView";
import { Numeral } from "../paper";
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
