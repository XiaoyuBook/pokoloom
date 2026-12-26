import { useEffect, useState } from "react";

export type ThemeChoice = "system" | "dark" | "light";
const KEY = "pokoloom.theme";

function stored(): ThemeChoice {
  try {
    const value = localStorage.getItem(KEY);
    return value === "dark" || value === "light" ? value : "system";
  } catch {
    return "system";
  }
}

/** 主题写在根节点的 `data-theme` 上，变量见 `styles.css`。每个窗口各用一次，在一处更换，其他窗口跟着变。 */
export function useTheme(): [ThemeChoice, (choice: ThemeChoice) => void] {
  const [choice, setChoice] = useState(stored);

  useEffect(() => {
    const follow = () => setChoice(stored());
    addEventListener("storage", follow);
    return () => removeEventListener("storage", follow);
  }, []);

  useEffect(() => {
    const light = matchMedia("(prefers-color-scheme: light)");
    const apply = () => {
      const system = light.matches ? "light" : "dark";
      document.documentElement.dataset.theme = choice === "system" ? system : choice;
    };
    apply();
    light.addEventListener("change", apply);
    return () => light.removeEventListener("change", apply);
  }, [choice]);

  const choose = (next: ThemeChoice) => {
    setChoice(next);
    try {
      localStorage.setItem(KEY, next);
    } catch {
      // 存不下时只在本次运行中生效。
    }
  };
  return [choice, choose];
}
