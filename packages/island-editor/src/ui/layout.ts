import { type RefObject, useLayoutEffect, useState } from "react";
import type { Insets } from "../render/CameraRig";

/** 小于这个宽度时，物件列表平时收起。 */
const NARROW = 860;

export function useNarrow(frame: RefObject<HTMLElement | null>): boolean {
  const [narrow, setNarrow] = useState(false);
  useLayoutEffect(() => {
    const element = frame.current;
    if (!element || typeof ResizeObserver === "undefined") return;
    const measure = () => setNarrow(element.clientWidth > 0 && element.clientWidth < NARROW);
    measure();
    const watch = new ResizeObserver(measure);
    watch.observe(element);
    return () => watch.disconnect();
  }, [frame]);
  return narrow;
}

/**
 * 面板从四边各遮住画面多少。带 `data-edge` 的元素算数，暂时收起来的（`data-away`）不算。
 * 按排版后的位置量，不受滑入动画影响。
 */
export function insetsOf(frame: HTMLElement): Insets {
  const insets = { left: 0, right: 0, top: 0, bottom: 0 };
  const { offsetWidth: width, offsetHeight: height } = frame;
  for (const el of frame.querySelectorAll<HTMLElement>("[data-edge]")) {
    if (el.dataset.away !== undefined || el.offsetWidth === 0) continue;
    const { offsetLeft: left, offsetTop: top } = el;
    switch (el.dataset.edge) {
      case "left":
        insets.left = Math.max(insets.left, left + el.offsetWidth);
        break;
      case "right":
        insets.right = Math.max(insets.right, width - left);
        break;
      case "top":
        insets.top = Math.max(insets.top, top + el.offsetHeight);
        break;
      case "bottom":
        insets.bottom = Math.max(insets.bottom, height - top);
    }
  }
  return insets;
}
