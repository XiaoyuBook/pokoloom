import { useEffect, useState, useSyncExternalStore } from "react";

export type ThemeChoice = "system" | "light" | "dark";
const KEY = "pokoloom.theme";

function stored(): ThemeChoice {
  try {
    const value = localStorage.getItem(KEY);
    return value === "dark" || value === "light" ? value : "system";
  } catch {
    return "system";
  }
}

export interface Theme {
  readonly choice: ThemeChoice;
  /** 此刻显示的是不是夜晚。 */
  readonly night: boolean;
  /** 依次换时轮到哪一个：先换成与系统相反的，看得出变化，再换成相同的，最后回到跟随系统。 */
  readonly next: ThemeChoice;
  readonly choose: (choice: ThemeChoice) => void;
}

/** 主题写在根节点的 `data-theme` 上，变量见 `styles.css`。每个窗口各用一次，在一处更换，其他窗口跟着变。 */
export function useTheme(): Theme {
  const [choice, setChoice] = useState(stored);
  const day = useMedia("(prefers-color-scheme: light)");
  const night = choice === "system" ? !day : choice === "dark";
  const [flipped, same] = day ? (["dark", "light"] as const) : (["light", "dark"] as const);
  const next = choice === "system" ? flipped : choice === flipped ? same : "system";

  useEffect(() => {
    const follow = () => setChoice(stored());
    addEventListener("storage", follow);
    return () => removeEventListener("storage", follow);
  }, []);

  useEffect(() => {
    document.documentElement.dataset.theme = night ? "dark" : "light";
  }, [night]);

  const choose = (next: ThemeChoice) => {
    setChoice(next);
    try {
      localStorage.setItem(KEY, next);
    } catch {
      // 存不下时只在本次运行中生效。
    }
  };
  return { choice, night, next, choose };
}

export function useMedia(query: string): boolean {
  return useSyncExternalStore(
    (changed) => {
      const media = matchMedia(query);
      media.addEventListener("change", changed);
      return () => media.removeEventListener("change", changed);
    },
    () => matchMedia(query).matches,
  );
}
