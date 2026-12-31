import { type CSSProperties, useEffect, useRef, useState } from "react";
import { type EditorSession, placeNear } from "../core";
import { Icon, Numeral } from "../paper";
import type { IslandView } from "../render/IslandView";
import { MiniMap } from "./MiniMap";
import { SurveyLegend, sourceText, trustText } from "./Survey";
import { keepClear } from "./layout";
import { useSession } from "./useSession";

/** 二到五个汉字：前面的字竖着排，最后一个字放大。地名的末字说的就是地形。 */
const HAN = /^\p{Script=Han}{2,5}$/u;

/** 名字的大字排法。印在海面上的那一份见 `render/Title.ts`。 */
function BigName({ children: name }: { children: string }) {
  if (!HAN.test(name)) return <span className="pl-name-line">{name}</span>;
  const lead = [...name];
  const last = lead.pop();
  return (
    <>
      <span className="pl-name-lead">
        {lead.map((char, i) => (
          <span key={i}>{char}</span>
        ))}
      </span>
      <span className="pl-name-last">{last}</span>
    </>
  );
}

/** 左上角：现在在哪里。俯瞰时名字印在海面上，这里只写旁边的说明。 */
export function Place({
  session,
  view,
  title,
  onVisit,
  onLeave,
}: {
  session: EditorSession;
  /** 三维画面不可用时为 null，名字改用网页来写。 */
  view: IslandView | null;
  title: string;
  onVisit: (x: number, z: number) => void;
  onLeave: () => void;
}) {
  const plan = useSession(session, (s) => s.plan);
  const plot = useSession(session, (s) => s.plot);
  const [edge, setEdge] = useState({ right: 0, bottom: 0 });
  useEffect(() => view?.watchTitle(setEdge), [view]);
  /** 俯瞰时是岛名旁边的说明，在地块里是左上角的一整块。 */
  const print = useRef<HTMLDivElement>(null);
  // 岛名的大小变了，说明的位置也会变，要重新告诉地名和箭头避开哪里。
  useEffect(() => {
    if (view && print.current) return keepClear(view, print.current);
  }, [view, edge, plot]);
  const { name } = plan.terrain;
  const { size } = plan.bounds;

  if (!plot) {
    return (
      <div
        className="pl-where"
        style={{ "--pl-title-right": `${edge.right}px`, "--pl-title-bottom": `${edge.bottom}px` } as CSSProperties}
      >
        <h2 className={view ? "pl-unseen" : "pl-name"}>
          <BigName>{title}</BigName>
        </h2>
        <div ref={print} className="pl-note pl-printed">
          <Status session={session} />
          {view && <p>{`点岛上任意一处，${session.canBuild ? "去那里建造" : "走近看看"}`}</p>}
          <p>{trustText(plan.terrain)}</p>
          <SurveyLegend session={session} onVisit={onVisit} />
        </div>
      </div>
    );
  }
  return (
    <div ref={print} className="pl-where" data-inside>
      {session.hasOverview && (
        <div className="pl-stamp pl-map-stamp">
          <MiniMap session={session} view={view} onVisit={onVisit} />
          <button type="button" className="pl-back" title="回到全岛（Esc）" onClick={onLeave}>
            <Icon name="back" />
            全岛
          </button>
        </div>
      )}
      <div>
        <div className="pl-where-line">
          <h2 className="pl-name">
            <BigName>{placeNear(plan, plot)?.name ?? name ?? "空白平台"}</BigName>
          </h2>
          <div className="pl-note pl-printed">
            <Status session={session} />
            <p>{`范围 ${size.x}×${size.y}×${size.z}`}</p>
          </div>
        </div>
        <Coordinates session={session} />
      </div>
      <SurveyLegend session={session} onVisit={onVisit} />
    </div>
  );
}

/** 光标的坐标，像信封上的邮政编码，一格一个数字。没有指着地面时空着。 */
function Coordinates({ session }: { session: EditorSession }) {
  const cursor = useSession(session, (s) => s.cursor);
  const { terrain, bounds } = useSession(session, (s) => s.plan);
  const { min, size } = bounds;
  const source = cursor && sourceText(terrain, cursor.x - min.x, cursor.z - min.z);
  const text = cursor
    ? `x ${cursor.x}，y ${cursor.y}，z ${cursor.z}${source ? `，${source}` : ""}`
    : "指向地面查看坐标";
  return (
    <p className="pl-coordinates" title={text}>
      <span className="pl-unseen">{text}</span>
      {(["x", "y", "z"] as const).map((axis) => {
        const digits = String(size[axis] - 1).length;
        const value = cursor ? String(cursor[axis]).padStart(digits, "0") : " ".repeat(digits);
        return (
          <span key={axis} aria-hidden="true">
            <i className="pl-printed">{axis}</i>
            {[...value].map((digit, i) => (
              <b key={i}>
                {digit !== " " && (
                  <Numeral size={15} weight={17}>
                    {digit}
                  </Numeral>
                )}
              </b>
            ))}
          </span>
        );
      })}
      {source && (
        <span className="pl-source pl-printed" aria-hidden="true">
          {source}
        </span>
      )}
    </p>
  );
}

/** 规划了多少，和现场是什么关系。没有核对过的都只算画在纸上。 */
function Status({ session }: { session: EditorSession }) {
  const plan = useSession(session, (s) => s.plan);
  const dirty = useSession(session, (s) => s.dirty);
  const hasSite = useSession(session, (s) => s.site !== null);
  useSession(session, (s) => s.revision);
  const count = plan.pieces.size;
  return (
    <div className="pl-status">
      <p>
        <strong>
          {count > 0 ? `${count.toLocaleString("en")} 件` : session.canBuild ? "还没放东西" : `${plan.terrain.survey ? "" : "示意小岛，"}还不能摆东西`}
        </strong>
        {count > 0 && !hasSite && "，都还在纸上"}
        {dirty && "，改动没保存"}
      </p>
      {hasSite && (
        <p className="pl-legend">
          <i className="pl-key pl-key-plan" />
          计划
          <i className="pl-key pl-key-confirmed" />
          现场已确认占用
          <i className="pl-key pl-key-unknown" />
          未知
        </p>
      )}
    </div>
  );
}
