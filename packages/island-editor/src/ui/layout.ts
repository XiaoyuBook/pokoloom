import { type RefObject, useLayoutEffect, useState } from "react";
import type { Insets } from "../render/CameraRig";
import type { IslandView } from "../render/IslandView";

/**
 * 画面有多宽。`narrow` 时物件列表平时收起，地块让开工具条，不被它压住；
 * `slim` 时旁边也放不下了，地块排到工具条下面。界限和样式表里的一致。
 */
export type Room = "wide" | "narrow" | "slim";
const roomOf = (width: number): Room => (width === 0 || width >= 860 ? "wide" : width >= 640 ? "narrow" : "slim");

export function useRoom(frame: RefObject<HTMLElement | null>): Room {
  const [room, setRoom] = useState<Room>("wide");
  useLayoutEffect(() => {
    const element = frame.current;
    if (!element || typeof ResizeObserver === "undefined") return;
    const measure = () => setRoom(roomOf(element.clientWidth));
    measure();
    const watch = new ResizeObserver(measure);
    watch.observe(element);
    return () => watch.disconnect();
  }, [frame]);
  return room;
}

/** 让地名和箭头避开画面上的这个元素。返回的函数用来取消。 */
export function keepClear(view: IslandView, element: HTMLElement): () => void {
  const frame = element.closest<HTMLElement>(".pl-island-frame")!;
  let free: (() => void) | undefined;
  const watch = new ResizeObserver(() => {
    free?.();
    const { offsetWidth: width, offsetHeight: height } = element;
    free = width > 0 && height > 0 ? view.keepClear({ ...offsetIn(frame, element), width, height }) : undefined;
  });
  // 它的位置会跟着画面的大小变。
  for (const one of [element, frame]) watch.observe(one);
  return () => {
    watch.disconnect();
    free?.();
  };
}

/** 离画面左上角多远。按排版的位置算，不管 `transform`。 */
function offsetIn(frame: HTMLElement, element: HTMLElement): { left: number; top: number } {
  let [left, top] = [0, 0];
  for (let at: Element | null = element; at instanceof HTMLElement && at !== frame; at = at.offsetParent) {
    left += at.offsetLeft;
    top += at.offsetTop;
  }
  return { left, top };
}

/**
 * 面板从四边各遮住画面多少。带 `data-edge` 的元素算数，暂时收起来的（在 `data-away` 里）不算。
 * 按排版后的位置量，不受滑入动画影响。
 */
export function insetsOf(frame: HTMLElement): Insets {
  const insets = { left: 0, right: 0, top: 0, bottom: 0 };
  const { offsetWidth: width, offsetHeight: height } = frame;
  for (const el of frame.querySelectorAll<HTMLElement>("[data-edge]")) {
    if (el.closest("[data-away]") || el.offsetWidth === 0) continue;
    const { left, top } = offsetIn(frame, el);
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
