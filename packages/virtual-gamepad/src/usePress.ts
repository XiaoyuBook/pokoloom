import { useEffect, useRef, type MouseEvent } from "react";

/**
 * 急停按钮用：一按下去就 `run`，不等松开，手滑到外面也算。只认左键、手指和笔尖，键盘和读屏软件也能按。
 * 把返回的属性放到按钮上。
 *
 * 听的是整个窗口：别的键按着时，指针可能归别的元素接管，按钮自己收不到事件，要看那个位置上是谁。
 */
export function usePress(enabled: boolean, run: () => void) {
  const ref = useRef<HTMLButtonElement>(null);
  const act = useRef(run);
  act.current = run;
  useEffect(() => {
    if (!enabled) return;
    const press = (event: PointerEvent) => {
      // 别的键正按着时，再按左键没有「按下」，只在「移动」里报告哪个键变了。平常的移动报告的是 -1。
      if (event.button !== 0 || (event.type === "pointermove" && (event.buttons & 1) === 0)) return;
      const there = document.elementFromPoint(event.clientX, event.clientY);
      if ([event.target as Node, there].some((one) => ref.current!.contains(one))) act.current();
    };
    addEventListener("pointerdown", press, true);
    addEventListener("pointermove", press, true);
    return () => {
      removeEventListener("pointerdown", press, true);
      removeEventListener("pointermove", press, true);
    };
  }, [enabled]);
  return {
    ref,
    // 键盘和读屏软件触发的点击没有「按下」这一步，次数是 0。鼠标和手指的那一次已经算过了。
    onClick: ({ detail }: MouseEvent) => {
      if (detail === 0) run();
    },
  };
}
