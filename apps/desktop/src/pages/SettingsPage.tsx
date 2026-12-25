import { ComingSoon } from "../components/ComingSoon";
import type { ThemeChoice } from "../theme";

const THEMES: [ThemeChoice, string][] = [
  ["system", "跟随系统"],
  ["dark", "深色"],
  ["light", "浅色"],
];

interface Props {
  theme: ThemeChoice;
  onTheme: (choice: ThemeChoice) => void;
}

export function SettingsPage({ theme, onTheme }: Props) {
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
      <ComingSoon
        title="设备连接"
        plans={[
          "选择采集卡，查看实时画面",
          "选择输入设备并测试连接",
          "接通后，顶部显示真实的设备状态，急停随之可用",
        ]}
      />
    </>
  );
}
