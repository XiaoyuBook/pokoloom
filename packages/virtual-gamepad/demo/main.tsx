import { StrictMode, useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { GamepadSession, VirtualGamepad, parseSettings, type GamepadSettings } from "../src/index.ts";
import {
  MOCK_EASYCON,
  MOCK_TWINJOY,
  MockControllerClient,
  type MockFaults,
} from "../src/mock-client.ts";
import "../src/style.css";
import "./demo.css";

const DEVICES = { twinjoy: MOCK_TWINJOY, easycon: MOCK_EASYCON, none: null };
const STORAGE_KEY = "pokoloom.virtual-gamepad.demo";

const client = new MockControllerClient();
client.faults.latencyMs = 40;
// 会话在页面级别创建，下面的「显示手柄」模拟切换页面。
const session = new GamepadSession(client);

function loadSettings(): GamepadSettings {
  try {
    return parseSettings(JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "null"));
  } catch {
    return parseSettings(null);
  }
}

function FaultSelect<K extends "submit" | "stop" | "connect">(props: {
  label: string;
  name: K;
  options: readonly (readonly [MockFaults[K], string])[];
}) {
  return (
    <label>
      {props.label}
      <select
        name={props.name}
        defaultValue={client.faults[props.name]}
        onChange={(event) => {
          client.faults[props.name] = event.target.value as MockFaults[K];
        }}
      >
        {props.options.map(([value, label]) => (
          <option key={value} value={value}>{label}</option>
        ))}
      </select>
    </label>
  );
}

function DeviceOutput() {
  const [output, setOutput] = useState(client.output());
  useEffect(() => {
    const timer = setInterval(() => setOutput(client.output()), 100);
    return () => clearInterval(timer);
  }, []);
  const { buttons, sticks, pointer } = output;
  return (
    <output>
      模拟设备收到：{buttons.join(" ") || "无按键"}；左摇杆 {sticks.left.x}, {sticks.left.y}；右摇杆{" "}
      {sticks.right.x}, {sticks.right.y}；位移 {pointer.x}, {pointer.y}
    </output>
  );
}

function Demo() {
  const [visible, setVisible] = useState(true);
  const [settings, setSettings] = useState(loadSettings);
  return (
    <>
      {visible && (
        <VirtualGamepad
          session={session}
          settings={settings}
          onSettingsChange={(next) => {
            setSettings(next);
            localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
          }}
        />
      )}
      <div className="demo">
        <details className="demo-panel" open>
          <summary>模拟设备控制台，不连接任何真实设备</summary>
          <form onSubmit={(event) => event.preventDefault()}>
            <label>
              设备
              <select
                name="device"
                onChange={(event) =>
                  client.setDevice(DEVICES[event.target.value as keyof typeof DEVICES])
                }
              >
                <option value="twinjoy">TwinJoy</option>
                <option value="easycon">伊机控 EasyCon</option>
                <option value="none">没有选择设备</option>
              </select>
            </label>
            <label>
              延迟（毫秒）
              <input
                name="latency"
                type="number"
                min={0}
                max={3000}
                defaultValue={client.faults.latencyMs}
                onChange={(event) => {
                  client.faults.latencyMs = Math.max(0, event.target.valueAsNumber || 0);
                }}
              />
            </label>
            <FaultSelect
              label="提交输入"
              name="submit"
              options={[
                ["ok", "正常"],
                ["lost", "未送达"],
                ["replyLost", "回复丢失"],
                ["hang", "没有回应"],
                ["busy", "自动施工占用"],
              ]}
            />
            <FaultSelect
              label="急停结果"
              name="stop"
              options={[
                ["firmwareProcessed", "固件已处理"],
                ["hostWritten", "仅已写出"],
                ["unconfirmed", "无法确认"],
                ["error", "调用失败"],
                ["hang", "没有回应"],
              ]}
            />
            <FaultSelect label="连接" name="connect" options={[["ok", "成功"], ["fail", "失败"]]} />
            <label>
              主题
              <select
                name="theme"
                onChange={(event) => {
                  document.documentElement.dataset.theme = event.target.value;
                }}
              >
                <option value="dark">深色</option>
                <option value="light">浅色</option>
              </select>
            </label>
            <button type="button" onClick={() => client.dropLink()}>拔线</button>
            <button type="button" onClick={() => setVisible(!visible)}>
              {visible ? "离开手柄页面" : "回到手柄页面"}
            </button>
          </form>
          <DeviceOutput />
        </details>
      </div>
    </>
  );
}

createRoot(document.getElementById("root")!).render(<StrictMode><Demo /></StrictMode>);
