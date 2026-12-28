import { useMemo, useRef } from "react";
import { type EditorSession, surveyCount } from "../core";
import { markSpots } from "../render/world/SurveyMarks";
import { useSession } from "./useSession";

const share = (part: number, all: number) => {
  if (part === 0) return "0%";
  const percent = (part / all) * 100;
  return percent < 0.1 ? "不到 0.1%" : `${percent.toFixed(percent < 10 ? 1 : 0)}%`;
};

/**
 * 扫描得到的地形上，看清、未知、矛盾各占多少。在地块里时只算这一块。
 * 色块上的图案与画面里的一致：未知是斜条纹，矛盾是叉；文字和数字也各自写明，不靠颜色辨认。
 */
export function SurveyLegend({
  session,
  onVisit,
}: {
  session: EditorSession;
  onVisit: (x: number, z: number) => void;
}) {
  const plan = useSession(session, (s) => s.plan);
  const plot = useSession(session, (s) => s.plot);
  const { terrain } = plan;
  const count = useMemo(() => surveyCount(terrain, plot), [terrain, plot]);
  const spots = useMemo(() => markSpots(terrain), [terrain]);
  const next = useRef(0);
  if (!count) return null;
  const { min } = plan.bounds;
  const visitNext = () => {
    const spot = spots[next.current++ % spots.length]!;
    onVisit(min.x + spot.x + 0.5, min.z + spot.z + 0.5);
  };
  return (
    <div className="pl-group pl-survey pl-num" role="group" aria-label="勘测状态">
      <span className="pl-survey-scope">{plot && session.hasOverview ? "这块地" : "全岛"}</span>
      <span title="扫描时看清了、可以照着规划的格子">
        <i className="pl-swatch pl-swatch-clear" />
        看清 {share(count.clear, count.cells)}
      </span>
      <span title="没扫到或没看清的格子。不要当成空地">
        <i className="pl-swatch pl-swatch-unknown" />
        未知 {share(count.unknown, count.cells)}
      </span>
      <span title="前后两次读数不一样的格子，要先到现场核对">
        <i className="pl-swatch pl-swatch-conflict" />
        矛盾 {count.conflict} 格
      </span>
      {spots.length > 0 && (
        <button
          type="button"
          className="pl-button"
          title={`全岛共有 ${spots.length} 处矛盾，逐处去看`}
          onClick={visitNext}
        >
          下一处矛盾
        </button>
      )}
    </div>
  );
}
