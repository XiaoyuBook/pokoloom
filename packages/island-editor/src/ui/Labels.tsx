import { type ReactNode, useEffect, useMemo, useRef } from "react";
import { type EditorSession, type Vec3, landmarks, vec } from "../core";
import type { IslandView } from "../render/IslandView";
import { Icon } from "./Icon";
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
  at: Vec3;
  toward?: Vec3;
  weight?: number;
  className?: string;
  children: ReactNode;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const { x, y, z } = at;
  const { x: tx, z: tz } = toward ?? at;
  useEffect(
    () =>
      view.pin(
        ref.current!,
        vec(x, y, z),
        tx === x && tz === z ? undefined : vec(tx, y, tz),
        weight,
      ),
    [view, x, y, z, tx, tz, weight],
  );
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
            {name && <span className="pl-place-name">{name}</span>}
            {count > 0 && (
              <span className="pl-built pl-num">
                <Icon name="place" />
                {count.toLocaleString("en")}
              </span>
            )}
          </button>
        </Pin>
      ))}
    </>
  );
}

/** 放不下的原因，写在预览旁边。 */
export function ProblemBubble({ session, view }: Props) {
  const preview = useSession(session, (s) => s.preview);
  const problem = preview?.problems[0];
  if (!preview || !problem) return null;
  const { min, size } = preview.box;
  return (
    <Pin view={view} at={vec(min.x + size.x / 2, min.y + size.y + 0.4, min.z + size.z / 2)}>
      <p className="pl-problem">{problem.message}</p>
    </Pin>
  );
}
