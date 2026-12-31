import { useEffect, useRef } from "react";

/** 正在问一件事时，Esc 只收回这一件，焦点在哪里都一样。听的是 window，赶在信纸和编辑器前面。 */
export function useEscape(asking: boolean, cancel: () => void): void {
  const latest = useRef(cancel);
  latest.current = cancel;
  useEffect(() => {
    if (!asking) return;
    const onEscape = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.repeat) return;
      event.preventDefault();
      event.stopPropagation();
      latest.current();
    };
    addEventListener("keydown", onEscape, true);
    return () => removeEventListener("keydown", onEscape, true);
  }, [asking]);
}
