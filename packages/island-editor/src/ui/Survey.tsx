import { useMemo, useRef } from "react";
import { type EditorSession, SURVEY, type Terrain, surveyCount } from "../core";
import { changeSpots, markSpots } from "../render/world/SurveyMarks";
import { useSession } from "./useSession";

const share = (part: number, all: number) => {
  if (part === 0) return "0%";
  const percent = (part / all) * 100;
  return percent < 0.1 ? "不到 0.1%" : `${percent.toFixed(percent < 10 ? 1 : 0)}%`;
};

/**
 * 地形的数据从哪来、各占多少。在地块里时只算这一块。没有默认岛或没改正过时，不列那一项。
 * 色块上的图案与画面里的一致：默认是圆点，改正过的是方框，未知是斜条纹，矛盾是叉；文字和数字也各自写明，不靠颜色辨认。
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
  const changes = useMemo(() => changeSpots(terrain), [terrain]);
  const next = useRef(0);
  const nextChange = useRef(0);
  if (!count) return null;
  const { min } = plan.bounds;
  const visitNext = (list: readonly { x: number; z: number }[], turn: { current: number }) => {
    const spot = list[turn.current++ % list.length]!;
    onVisit(min.x + spot.x + 0.5, min.z + spot.z + 0.5);
  };
  return (
    <div className="pl-survey pl-printed pl-num" role="group" aria-label="勘测状态">
      <span>{plot && session.hasOverview ? "这块地" : "全岛"}</span>
      {terrain.survey?.includes(SURVEY.preset) && (
        <span title="随软件带的初始地形，大家一样。你岛上是不是还这样，没有核实过">
          <i className="pl-swatch pl-swatch-preset" />
          默认 {share(count.preset, count.cells)}
        </span>
      )}
      <span title="在你岛上扫描时看清了的格子">
        <i className="pl-swatch pl-swatch-clear" />
        扫描看清 {share(count.clear, count.cells)}
      </span>
      {terrain.survey?.includes(SURVEY.edited) && (
        <span title="你自己改正过的格子，扫描不会再改它">
          <i className="pl-swatch pl-swatch-edited" />
          改过 {count.edited} 格
        </span>
      )}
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
          title={`全岛共有 ${spots.length} 处矛盾，逐处去看`}
          onClick={() => visitNext(spots, next)}
        >
          下一处矛盾
        </button>
      )}
      {changes.length > 0 && (
        <button
          type="button"
          title={`全岛有 ${terrain.changes.length} 格与初始地形不同，逐处去看`}
          onClick={() => visitNext(changes, nextChange)}
        >
          下一处改动
        </button>
      )}
    </div>
  );
}

const SOURCES: Record<number, string> = {
  [SURVEY.clear]: "本人扫描",
  [SURVEY.edited]: "本人改过",
  [SURVEY.preset]: "默认，没有核实过",
  [SURVEY.unknown]: "未知",
  [SURVEY.conflict]: "本人扫描，前后矛盾",
  [SURVEY.outside]: "默认，不属于岛",
};
/** 这一列的数据从哪来。没有勘测数据的地形返回 null。 */
export function sourceText(terrain: Terrain, x: number, z: number): string | null {
  if (!terrain.survey || !terrain.inside(x, z)) return null;
  const changed = terrain.changes.some((c) => c.x === x && c.z === z);
  return `来源：${SOURCES[terrain.surveyAt(x, z)]}${changed ? "，与默认不同" : ""}`;
}

/** 这片地形能信到什么程度。 */
export function trustText({ survey, name }: Terrain): string {
  if (survey?.includes(SURVEY.preset)) return "带圆点的是初始地形，没有核实过你岛上是不是还这样；带条纹的是未知";
  if (survey) return "地形来自扫描，只代表扫的那一刻；带条纹的是未知，带叉的是矛盾";
  return name ? "地形是示意的，不是你岛上的实际地形" : "地面是空白的，不代表实际地形";
}
