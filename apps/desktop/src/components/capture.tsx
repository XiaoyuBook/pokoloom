import type { CaptureState, CaptureView, SourceKind } from "../api";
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

/** 票签和信纸共用，说法才会一致。测试画面不能说成「正在采集」。 */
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
    <p className="pl-app-warning" role="status">
      <strong>{unreleased.title}。</strong>
      {unreleased.fix}
    </p>
  );
}
