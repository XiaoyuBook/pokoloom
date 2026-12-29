import { StrictMode, useState } from "react";
import { createRoot } from "react-dom/client";
import {
  GamepadSession,
  KeyMap,
  PAD_SIZES,
  Pad,
  parseSettings,
  type ControlMode,
  type PadSettings,
  type PadSize,
} from "../src/index.ts";
import { MOCK_EASYCON, MockControllerClient, MockPadClient } from "../src/mock-client.ts";
import "../src/style.css";
import "./demo.css";

const STORAGE_KEY = "pokoloom.pad.demo";

/** 一种情形：先连上模拟设备，再摆成想看的样子。 */
interface Story {
  readonly name: string;
  readonly mode?: ControlMode;
  readonly size?: PadSize;
  readonly device?: typeof MOCK_EASYCON;
  readonly arrange?: (client: MockControllerClient, pad: MockPadClient) => void;
}

const holding = {
  buttons: ["a", "zl", "up"] as const,
  sticks: { left: { x: 0.7, y: 0.7 }, right: { x: 0, y: 0 } },
};
const STORIES: readonly Story[] = [
  { name: "键盘归主机，按着几个键", arrange: (client, pad) => (pad.enter("keys"), client.hold(holding)) },
  { name: "已暂停" },
  { name: "键鼠模式，只交出键盘", mode: "pointer", arrange: (_, pad) => pad.enter("keys") },
  {
    name: "鼠标也归主机",
    mode: "pointer",
    arrange: (client, pad) => {
      pad.enter("all");
      pad.set({ moved: { x: 50, y: 30 } });
      client.hold({ buttons: ["r"], sticks: { left: { x: 0, y: 1 }, right: { x: 0, y: 0 } } });
    },
  },
  {
    name: "主机指针睡着了",
    mode: "pointer",
    arrange: (client, pad) => (pad.enter("all"), client.hold({ pointerAsleep: true })),
  },
  { name: "鼠标闲置归还", mode: "pointer", arrange: (_, pad) => pad.set({ grab: "keys", notice: "mouseIdle" }) },
  { name: "前台是管理员窗口", arrange: (_, pad) => pad.set({ notice: "elevated" }) },
  { name: "锁屏", arrange: (_, pad) => pad.set({ notice: "away" }) },
  { name: "系统不再交来按键", arrange: (_, pad) => pad.set({ notice: "lost" }) },
  { name: "在主窗口里打字", arrange: (_, pad) => pad.set({ notice: "typing" }) },
  { name: "按住 Esc", arrange: (_, pad) => pad.set({ stopping: true }) },
  { name: "设备操作", arrange: (client) => client.set({ operating: true }) },
  { name: "自动施工占用", arrange: (client) => client.set({ occupied: true }) },
  { name: "断线", arrange: (client) => client.dropLink() },
  {
    // 说明最长的一种，小号窗口里也要全部看得到。
    name: "没有设备回应",
    arrange: (client) =>
      client.set({
        connection: "disconnected",
        error:
          "这个端口上没有设备回应。已试过全部通信速率。确认设备类型和端口都选对了，开发板已通电并刷好固件，再重新连接。游戏画面若在动，请立即拔掉开发板的电。",
      }),
  },
  { name: "急停完成", arrange: (client) => void client.emergencyStop() },
  {
    name: "急停无法确认",
    arrange: (client) => ((client.faults.stop = "unconfirmed"), void client.emergencyStop()),
  },
  {
    name: "急停无法确认，正在重新连接",
    arrange: async (client) => {
      client.faults.stop = "unconfirmed";
      await client.emergencyStop();
      client.set({ connection: "connecting" });
    },
  },
  {
    name: "伊机控断线",
    device: MOCK_EASYCON,
    arrange: (client) => client.dropLink(),
  },
  { name: "伊机控", device: MOCK_EASYCON, arrange: (_, pad) => pad.enter("keys") },
];

function Stage({ story, size }: { story: Story; size: PadSize }) {
  const [parts] = useState(() => {
    const client = new MockControllerClient(story.device);
    const [session, pad] = [new GamepadSession(client), new MockPadClient()];
    void client.connect(story.mode ?? "gamepad").then(() => story.arrange?.(client, pad));
    return { session, pad };
  });
  const [width, height] = PAD_SIZES[size];
  return (
    <figure>
      <div className="demo-window" style={{ width, height }}>
        <Pad {...parts} size={size} />
      </div>
      <figcaption>{story.name}</figcaption>
    </figure>
  );
}

const editing = new MockControllerClient();
const editor = new GamepadSession(editing);
void editing.connect("gamepad").then(() => editing.hold(holding));

function loadSettings(): PadSettings {
  try {
    return parseSettings(JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "null"));
  } catch {
    return parseSettings(null);
  }
}

function Demo() {
  const [settings, setSettings] = useState(loadSettings);
  const [mode, setMode] = useState<ControlMode>("gamepad");
  const [theme, setTheme] = useState("light");
  const save = (next: PadSettings) => {
    setSettings(next);
    localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
  };
  document.documentElement.dataset.theme = theme;
  return (
    <main className="demo">
      <form onSubmit={(event) => event.preventDefault()}>
        <label>
          悬浮窗大小
          <select
            name="size"
            value={settings.size}
            onChange={(event) => save({ ...settings, size: event.target.value as PadSize })}
          >
            <option value="s">小</option>
            <option value="m">中</option>
            <option value="l">大</option>
          </select>
        </label>
        <label>
          键位
          <select name="mode" value={mode} onChange={(event) => setMode(event.target.value as ControlMode)}>
            <option value="gamepad">键盘</option>
            <option value="pointer">键盘加鼠标</option>
          </select>
        </label>
        <label>
          主题
          <select name="theme" value={theme} onChange={(event) => setTheme(event.target.value)}>
            <option value="light">白天</option>
            <option value="dark">夜晚</option>
          </select>
        </label>
      </form>
      <section className="demo-stories">
        {STORIES.map((story) => (
          <Stage key={story.name} story={story} size={settings.size} />
        ))}
      </section>
      <div className="demo-letter">
        <KeyMap session={editor} mode={mode} settings={settings} onChange={save} />
      </div>
    </main>
  );
}

createRoot(document.getElementById("root")!).render(<StrictMode><Demo /></StrictMode>);
