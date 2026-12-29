import { type CSSProperties, useEffect, useRef, useState } from "react";
import { type EditorSession, placeNear } from "../core";
import { Icon, Numeral } from "../paper";
import type { IslandView } from "../render/IslandView";
import { MiniMap } from "./MiniMap";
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
  const note = useRef<HTMLDivElement>(null);
  // 岛名和窗口的大小变了，说明的位置也会变，要重新告诉地名避开哪里。
  useEffect(() => {
    const element = note.current;
    if (!view || !element) return;
    const watch = new ResizeObserver(() => {
      const { offsetLeft: left, offsetTop: top, offsetWidth: width, offsetHeight: height } = element;
      view.keepClear({ left, top, width, height });
    });
    watch.observe(element);
    return () => {
      watch.disconnect();
      view.keepClear(null);
    };
  }, [view, edge, plot]);
  const { name } = plan.terrain;

  if (!plot) {
    return (
      <div
        className="pl-where"
        style={{ "--pl-title-right": `${edge.right}px`, "--pl-title-bottom": `${edge.bottom}px` } as CSSProperties}
      >
        <h2 className={view ? "pl-unseen" : "pl-name"}>
          <BigName>{title}</BigName>
        </h2>
        <div ref={note} className="pl-note pl-printed">
          <Status session={session} />
          {view && <p>点岛上任意一处，去那里建造</p>}
          <p>{name ? "地形是示意的，不是你岛上的实际地形" : "地面是空白的，不代表实际地形"}</p>
        </div>
      </div>
    );
  }
  return (
    <div className="pl-where" data-inside>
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
          </div>
        </div>
        <Coordinates session={session} />
      </div>
    </div>
  );
}

/** 光标的坐标，像信封上的邮政编码，一格一个数字。没有指着地面时空着。 */
function Coordinates({ session }: { session: EditorSession }) {
  const cursor = useSession(session, (s) => s.cursor);
  const size = useSession(session, (s) => s.plan.bounds.size);
  const text = cursor ? `x ${cursor.x}，y ${cursor.y}，z ${cursor.z}` : "指向地面查看坐标";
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
  const { size } = plan.bounds;
  return (
    <div className="pl-status">
      <p title={`范围 ${size.x}×${size.y}×${size.z}`}>
        <strong>{count > 0 ? `${count.toLocaleString("en")} 件` : "还没放东西"}</strong>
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
