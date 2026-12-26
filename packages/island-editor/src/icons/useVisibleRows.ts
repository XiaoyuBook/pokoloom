import { useCallback, useLayoutEffect, useState } from "react";

const OVERSCAN = 4;
/** 还没有布局时（例如刚挂载）按这个高度估算。 */
const GUESSED_HEIGHT = 600;

export interface VisibleRows {
  /** 交给滚动容器的 ref。 */
  readonly ref: (element: HTMLElement | null) => void;
  /** 需要渲染的行：从 first 开始，到 end 之前。 */
  readonly first: number;
  readonly end: number;
  /** 滚动到能看见这一行的位置。 */
  readonly reveal: (row: number) => void;
}

/** 等高长列表：只渲染滚动到的那一段 */
export function useVisibleRows(count: number, rowHeight: number): VisibleRows {
  const [element, setElement] = useState<HTMLElement | null>(null);
  const [range, setRange] = useState({ first: 0, rows: Math.ceil(GUESSED_HEIGHT / rowHeight) });

  useLayoutEffect(() => {
    if (!element) return;
    const measure = () => {
      const first = Math.floor(element.scrollTop / rowHeight);
      const rows = Math.ceil((element.clientHeight || GUESSED_HEIGHT) / rowHeight) + 1;
      setRange((old) => (old.first === first && old.rows === rows ? old : { first, rows }));
    };
    measure();
    element.addEventListener("scroll", measure, { passive: true });
    const resize = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(measure);
    resize?.observe(element);
    return () => {
      element.removeEventListener("scroll", measure);
      resize?.disconnect();
    };
  }, [element, rowHeight]);

  const reveal = useCallback(
    (row: number) => {
      if (!element) return;
      const top = row * rowHeight;
      const room = (element.clientHeight || GUESSED_HEIGHT) - rowHeight;
      if (top < element.scrollTop) element.scrollTop = top;
      else if (top > element.scrollTop + room) element.scrollTop = top - room;
    },
    [element, rowHeight],
  );

  // 筛选后行数变少，滚动位置要等下一次滚动事件才更新，这里先收回到末尾。
  const start = Math.min(range.first, Math.max(0, count - range.rows));
  return {
    ref: setElement,
    first: Math.max(0, start - OVERSCAN),
    end: Math.min(count, start + range.rows + OVERSCAN),
    reveal,
  };
}
