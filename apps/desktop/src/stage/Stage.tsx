import { Icon, Wordmark } from "@pokoloom/island-editor/paper";
import { createContext, use, useCallback, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { CSSProperties, MouseEvent, ReactNode, RefObject } from "react";
import { PAPER, PEEK, RIM, arrange, other, paperOf } from "./layout";
import type { Lead, Size, StageLayout } from "./layout";
import { playPaste, playSlide, playSwap } from "./motion";

interface StageValue {
  readonly lead: Lead;
  readonly layout: StageLayout;
  /** 正在互换。这时两张画面都可能铺满窗口。 */
  readonly moving: boolean;
  /** 小图收到了窗口边上。 */
  readonly tucked: boolean;
  /** 此刻按 F 能不能互换。 */
  readonly shortcut: boolean;
  readonly onSwap: () => void;
  readonly onTuck: () => void;
  /** 游戏画面撤走了。 */
  readonly onPeel: () => void;
  readonly cards: RefObject<Partial<Record<Lead, HTMLElement | null>>>;
}
const StageContext = createContext<StageValue | null>(null);
export const useStage = (): StageValue => use(StageContext)!;

interface StageProps {
  lead: Lead;
  shortcut: boolean;
  onSwap: () => void;
  children: ReactNode;
}

/** 铺满窗口的主角，和缩成邮票贴在一边的另一张画面。两张一直都在，互换时只改位置和大小。 */
export function Stage({ lead, shortcut, onSwap, children }: StageProps) {
  const root = useRef<HTMLDivElement>(null);
  const cards = useRef<Partial<Record<Lead, HTMLElement | null>>>({});
  const size = useSize(root);
  // 换了主角，从这一次渲染起就算在路上：两层白边都要在，动画才接得上。
  const [turn, setTurn] = useState({ lead, moving: false });
  if (turn.lead !== lead) setTurn({ lead, moving: true });
  const { moving } = turn;
  // 谁做主角时要不要收起小图，分开记：看游戏时收起的岛，换回来再换过去，仍是收起的。
  const [tucks, setTucks] = useState<Readonly<Record<Lead, boolean>>>({ island: false, game: false });
  const tucked = tucks[lead];
  // 撤走之后不再算收起：「贴邮票处」要整个看得见，再连上时也能直接看到画面。
  const onPeel = useCallback(() => setTucks((now) => (now.island ? { ...now, island: false } : now)), []);
  const layout = useMemo(() => arrange(size, lead, tucked), [size, lead, tucked]);
  // 岛的右上角始终给小图留着地方，互换前后镜头才不会动。
  const { paper } = useMemo(() => arrange(size, "island"), [size]);
  // 收起来就只露一条边，底下的地名和箭头又看得到了。
  const corner = useMemo(() => size.width - arrange(size, "island", tucks.island).paper.x, [size, tucks.island]);

  useLayoutEffect(() => {
    if (!turn.moving) return;
    const settle = () => setTurn((now) => (now === turn ? { lead: turn.lead, moving: false } : now));
    const [before, after] = [other(turn.lead), turn.lead].map((one) => arrange(size, one, tucks[one])) as [
      StageLayout,
      StageLayout,
    ];
    return playSwap(root.current!, cards.current, turn.lead, before, after, settle);
    // 播放途中改变窗口大小时不重播，结束后就是新的位置。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [turn]);

  const value = useMemo(() => {
    const onTuck = () => {
      setTucks((now) => ({ ...now, [lead]: !tucked }));
      const card = cards.current[other(lead)];
      if (card) playSlide(card, layout.card.x - arrange(size, lead, !tucked).card.x);
    };
    return { lead, layout, moving, tucked, shortcut, onSwap, onTuck, onPeel, cards };
  }, [size, lead, layout, moving, tucked, shortcut, onSwap, onPeel]);
  return (
    <div
      ref={root}
      className="pl-app-stage"
      data-narrow={layout.narrow || undefined}
      style={
        { "--pl-keep-top": `${paper.y + paper.height + 12}px`, "--pl-keep-corner": `${corner}px` } as CSSProperties
      }
    >
      <StageContext value={value}>{children}</StageContext>
    </div>
  );
}

const DEFAULT: Size = { width: 1280, height: 800 };
function useSize(element: RefObject<HTMLElement | null>): Size {
  const [size, setSize] = useState(DEFAULT);
  useLayoutEffect(() => {
    if (typeof ResizeObserver === "undefined") return;
    const measure = () => {
      const { clientWidth: width, clientHeight: height } = element.current!;
      if (width > 0 && height > 0) setSize((old) => (old.width === width && old.height === height ? old : { width, height }));
    };
    measure();
    const watch = new ResizeObserver(measure);
    watch.observe(element.current!);
    return () => watch.disconnect();
  }, [element]);
  return size;
}

/** 小图说明那一行里，收起按钮占多宽。 */
const TUCK = 26;

interface CardProps {
  id: Lead;
  /** 印在白边上，也用来念「让……做主角」。 */
  name: string;
  /** 右侧色条上的面值。 */
  value: ReactNode;
  /** 盖在画面上的说明，始终按正常大小显示。 */
  cover?: ReactNode;
  /** 贴在小图左边的东西。 */
  mark?: ReactNode;
  children: ReactNode;
}

/** 一张画面。做主角时铺满；缩小后露出四周的纸，成了一枚邮票。 */
export function Card({ id, name, value, cover, mark, children }: CardProps) {
  const { lead, layout, moving, tucked, shortcut, onSwap, onTuck, onPeel, cards } = useStage();
  const { edge, tab, caption } = PAPER;
  const small = lead !== id;
  const box = layout.full[id];
  const scale = layout.scales[id];
  const { card, paper, narrow } = layout;
  const element = useRef<HTMLElement>(null);
  const flip = (event: MouseEvent) => {
    onSwap();
    // 用键盘互换后，焦点跟到新的小图上，再按一次就换回来。鼠标点的不管，快捷键才归编辑器。
    if (event.detail === 0) {
      requestAnimationFrame(() => cards.current[id === "game" ? "island" : "game"]?.querySelector<HTMLElement>(".pl-app-card-flip")?.focus());
    }
  };
  useLayoutEffect(() => {
    cards.current[id] = element.current;
    // 岛一直都在；游戏画面在连上采集之后才贴上来。
    const cancel = id === "game" && lead !== id ? playPaste(element.current!, layout, scale) : undefined;
    return () => {
      cards.current[id] = null;
      cancel?.();
      if (id === "game") onPeel();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // 纸和说明按小图的大小排好，再放大同样的倍数抵消外层的缩小：互换途中，白边会跟着画面一起变。
  const zoom = 1 / scale;
  const picture = { width: box.width * scale, height: box.height * scale };
  const pin = (x: number, y: number): CSSProperties => ({ left: x * zoom, top: y * zoom, transform: `scale(${zoom})` });
  const stamp = paperOf(picture, narrow);
  return (
    <section
      ref={element}
      className="pl-app-card"
      data-card={id}
      data-small={small || undefined}
      data-moving={moving || undefined}
      data-tucked={(small && tucked) || undefined}
      aria-label={name}
      style={{
        width: box.width,
        height: box.height,
        transform: small ? `translate(${card.x}px, ${card.y}px) scale(${scale})` : `translate(${box.x}px, ${box.y}px)`,
      }}
    >
      {/* 铺满时的白边。互换途中两层都在，由动画交接。 */}
      {(!small || moving) && (
        <span
          className="pl-app-card-paper pl-stamp"
          style={{
            ...pin(-edge, -edge),
            width: picture.width + edge * 2,
            height: picture.height + edge + RIM * scale,
          }}
          aria-hidden="true"
        />
      )}
      {(small || moving) && (
        <div className="pl-app-card-paper" data-stamp="" style={{ ...pin(-edge, -edge), ...stamp }}>
          <span className="pl-stamp" aria-hidden="true" />
          {!narrow && (
            <div className="pl-app-card-tab" style={{ top: edge, right: edge, width: tab, height: picture.height }}>
              {value}
              <Wordmark size={14} upright />
            </div>
          )}
          <p className="pl-app-card-caption" style={{ height: caption, width: stamp.width - edge * 2 - TUCK }} aria-hidden="true">
            <b>{name}</b>
            <span>
              <Icon name="swap" />
              互换
            </span>
          </p>
          {!moving && mark}
        </div>
      )}
      <div className="pl-app-card-picture">{children}</div>
      <div
        className="pl-app-card-cover"
        style={small ? { ...pin(0, 0), width: card.width, height: card.height } : { width: "100%", height: "100%" }}
      >
        {cover}
        {small && !tucked && (
          <button
            type="button"
            className="pl-app-card-flip"
            style={{ left: -edge, top: -edge, width: paper.width, height: paper.height }}
            aria-label={`让${name}做主角`}
            title={shortcut ? "互换（F）" : "互换"}
            onClick={flip}
          />
        )}
        {small && (
          <button
            type="button"
            className="pl-app-card-tuck"
            style={
              tucked
                ? { left: -edge, top: -edge, width: PEEK, height: paper.height }
                : { left: paper.width - edge * 2 - TUCK, top: card.height - 4, width: TUCK + edge, height: caption + 4 }
            }
            aria-label={tucked ? `拿出${name}的小图` : `收起${name}的小图`}
            title={tucked ? "拿出小图" : "把小图收到窗口边上，不挡画面"}
            onClick={onTuck}
          >
            <Icon name="tuck" />
          </button>
        )}
      </div>
    </section>
  );
}
