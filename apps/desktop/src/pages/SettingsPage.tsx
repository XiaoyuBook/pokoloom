import type { CaptureController } from "../api";
import { CapturePicker } from "../components/CapturePicker";
import { href } from "../routes";
import type { ThemeChoice } from "../theme";

const THEMES: [ThemeChoice, string][] = [
  ["system", "跟随系统"],
  ["dark", "深色"],
  ["light", "浅色"],
];

interface Props {
  theme: ThemeChoice;
  onTheme: (choice: ThemeChoice) => void;
  capture: CaptureController;
}

export function SettingsPage({ theme, onTheme, capture }: Props) {
  return (
    <>
      <fieldset className="pl-app-choices">
        <legend>主题</legend>
        {THEMES.map(([value, label]) => (
          <label key={value}>
            <input type="radio" name="theme" checked={theme === value} onChange={() => onTheme(value)} />
            {label}
          </label>
        ))}
      </fieldset>
      <section>
        <h2>采集画面</h2>
        <p>
          开始后，在<a href={href("gamepad")}>虚拟手柄</a>页观看。只用来观看，不录制，也不识别内容。
        </p>
        <CapturePicker capture={capture} />
      </section>
    </>
  );
}
