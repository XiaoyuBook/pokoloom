import { useEffect, useState, useSyncExternalStore } from "react";
import { isCapturing } from "../api";
import type { CaptureController, CaptureState, CaptureView, SourceKind } from "../api";
import { issueMessage } from "../messages";

export const SOURCES: Record<SourceKind, string> = {
  obsWindow: "OBS 窗口",
  mediaFoundation: "采集卡（Media Foundation）",
  directShow: "采集卡（DirectShow）",
  testPattern: "测试画面",
};

const PHASES: Record<CaptureView["phase"], { state: string; label: string }> = {
  idle: { state: "disconnected", label: "未连接" },
  opening: { state: "connecting", label: "正在打开" },
  waiting: { state: "connecting", label: "等待画面" },
  live: { state: "connected", label: "正在采集" },
  stalled: { state: "stalled", label: "画面已停" },
  stopping: { state: "connecting", label: "正在停止" },
  failed: { state: "stopped", label: "已中断" },
};

/** 顶栏和面板共用，说法才会一致。测试画面不能说成「正在采集」。 */
export function describeCapture({ view, picture }: CaptureState): { state: string; label: string } {
  const { source } = view;
  const phase = view.phase === "live" && picture === "stale" ? "stalled" : view.phase;
  const { state, label } = PHASES[phase];
  if (source === "testPattern" && phase === "live") return { state, label: "测试画面" };
  if (source === "testPattern" && phase === "stalled") return { state, label: "测试画面已停" };
  return { state, label };
}

/** 有设备没有及时释放时的跨来源提醒，不含设备名和窗口标题。 */
export function CaptureUnreleasedNotice() {
  const unreleased = issueMessage("capture_not_released");
  return (
    <p className="pl-app-capture-held" role="status">
      <strong>{unreleased.title}。</strong>
      {unreleased.fix}
    </p>
  );
}

/** 选择来源、开始和停止。 */
export function CapturePicker({ capture }: { capture: CaptureController }) {
  const state = useSyncExternalStore(capture.subscribe, capture.getState);
  const { available, view, groups, listing, problem } = state;
  const [chosen, setChosen] = useState("");
  const running = isCapturing(view);
  const waitForList = available && !running && groups === null;
  useEffect(() => {
    if (waitForList) void capture.refresh();
  }, [waitForList, capture]);

  if (!available) return <p className="pl-app-hint">浏览器里不能采集画面，需要桌面软件。</p>;
  if (running || view.phase === "stopping") {
    return (
      <div className="pl-app-device-picker">
        <p>
          {view.source && SOURCES[view.source]}：{describeCapture(state).label}
        </p>
        <button
          type="button"
          className="pl-app-button pl-app-secondary"
          disabled={!running}
          onClick={() => void capture.stop()}
        >
          停止采集
        </button>
        {view.unreleased && <CaptureUnreleasedNotice />}
      </div>
    );
  }

  const code = problem ?? view.error;
  const issue = code && issueMessage(code);
  const known = groups?.some((group) => group.items.some((item) => String(item.id) === chosen)) ?? false;
  const failed = groups?.filter((group) => group.failed).map((group) => group.kind) ?? [];
  const cards = failed.filter((kind) => kind !== "obsWindow");
  const missing = [
    failed.includes("obsWindow") &&
      "查不到投影窗口属于哪个程序。让 OBS 和 PokoLoom 以相同权限运行（都用管理员身份，或都不用），再刷新来源。",
    cards.length > 0 && `没能列出${cards.map((kind) => SOURCES[kind]).join("、")}，其他来源仍可使用。`,
  ].filter(Boolean);
  const hasWindow = groups?.some((group) => group.kind === "obsWindow" && group.items.length > 0);
  return (
    <div className="pl-app-device-picker">
      <label>
        画面来源
        <select value={known ? chosen : ""} disabled={!groups} onChange={(event) => setChosen(event.target.value)}>
          <option value="">{groups ? "请选择" : "正在查找…"}</option>
          {groups
            ?.filter((group) => group.items.length > 0)
            .map((group) => (
              <optgroup key={group.kind} label={SOURCES[group.kind]}>
                {group.items.map((item) => (
                  <option key={item.id} value={item.id}>
                    {item.name || "彩条测试画面（不是主机画面）"}
                  </option>
                ))}
              </optgroup>
            ))}
        </select>
      </label>
      <button
        type="button"
        className="pl-app-button"
        disabled={!known || listing}
        onClick={() => void capture.start(Number(chosen))}
      >
        开始
      </button>
      <button
        type="button"
        className="pl-app-button pl-app-secondary"
        disabled={listing}
        onClick={() => void capture.refresh()}
      >
        {listing ? "正在查找…" : "刷新来源"}
      </button>
      <p className="pl-app-hint" role="status">
        {issue
          ? `${issue.title}。${issue.fix}`
          : missing.length > 0
            ? missing.join("")
            : hasWindow === false
              ? "没有找到 OBS 投影窗口。在 OBS 里右键预览画面，选「窗口投影」，再刷新来源。"
              : "OBS 正在使用采集卡时，请选 OBS 窗口。"}
      </p>
      {view.unreleased && <CaptureUnreleasedNotice />}
    </div>
  );
}
