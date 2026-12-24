import type { ReleaseReport, StopResult } from "./client.ts";
import type { SessionView } from "./session.ts";

/** 连接与急停的措辞。宿主的常驻状态栏也用它，两处说法才会一致。 */

const CONNECTION_LABELS = {
  disconnected: "未连接",
  connecting: "正在连接",
  connected: "已连接",
  occupied: "自动施工占用中",
  stopped: "急停后已停用",
} as const;

export interface ConnectionSummary {
  readonly state: keyof typeof CONNECTION_LABELS;
  readonly label: string;
}

export function describeConnection({ controller: { connection, occupied }, stop }: SessionView): ConnectionSummary {
  // 急停之后连接可能仍在，但必须重新连接才能继续。
  const halted = stop !== null && (stop.phase === "pending" || stop.cause === "emergencyStop");
  const state =
    connection !== "connected"
      ? connection
      : halted
        ? "stopped"
        : occupied
          ? "occupied"
          : connection;
  return { state, label: CONNECTION_LABELS[state] };
}

export interface StopButtonState {
  readonly disabled: boolean;
  readonly busy: boolean;
  readonly label: string;
}

/** 急停按钮能不能按、下方写什么。 */
export function describeStopButton({ controller: { connection }, stop }: SessionView): StopButtonState {
  const busy = stop?.phase === "pending";
  const disabled = connection === "disconnected";
  return { disabled, busy, label: disabled ? "未连接" : busy ? "正在发送" : "松键并停用" };
}

const STOP_TEXT: Record<StopResult, { title: string; next: string }> = {
  firmwareProcessed: {
    title: "固件已处理松键",
    next: "这不代表游戏已收到，请看游戏画面确认。",
  },
  hostWritten: {
    title: "松键指令已写出，固件没有回应",
    next: "不能确定按键已松开。请看游戏画面，如果还在动，断开设备电源。",
  },
  unconfirmed: {
    title: "无法确认是否松键",
    next: "设备可能仍按着键。请立即断开设备电源，再重新连接。",
  },
};
/** 断线后不会自己松键的设备：没写出松键就等于还按着，写出了也没有回报可看。 */
const HOLDING_TEXT: Record<StopResult, { title: string; next: string }> = {
  firmwareProcessed: STOP_TEXT.firmwareProcessed,
  hostWritten: {
    title: "松键指令已写出，有没有执行要看游戏画面",
    next: "这种设备不会回报，断开后也不会自己松键。如果画面还在动，立即拔掉开发板的电。",
  },
  unconfirmed: {
    title: "按键很可能还按着",
    next: "这种设备断线后不会自己松键，会一直按下去。请立即拔掉开发板的电，再重新连接。",
  },
};
const CAUSE_TEXT = { emergencyStop: "急停", disconnect: "断开", linkLost: "连接中断" } as const;

export interface StopReport {
  readonly result: StopResult | "pending" | "none";
  readonly title: string;
  readonly next: string;
}

/** 急停、断开或断线之后该告诉用户什么。主动断开且一切正常时返回 null。 */
export function describeStop({ stop }: SessionView): StopReport | null {
  if (stop === null) return null;
  if (stop.phase === "pending") {
    return { result: "pending", title: "急停：正在等待设备回应", next: "还不能确定按键已松开。" };
  }
  const { cause, result, holdsOnLinkLoss } = stop;
  if (cause === "disconnect" && result === "firmwareProcessed") return null;
  if (result === null) {
    return { result: "none", title: "急停：连接已取消", next: "设备还没有打开，没有发送过任何按键。" };
  }
  return { result, ...describeRelease({ cause, result, holdsOnLinkLoss }) };
}

/** 一次松键结果的说法，用于会话之外的记录，例如之前用过的设备。 */
export function describeRelease({
  cause,
  result,
  holdsOnLinkLoss,
}: Omit<ReleaseReport, "generation">): { title: string; next: string } {
  const { title, next } = (holdsOnLinkLoss ? HOLDING_TEXT : STOP_TEXT)[result];
  return { title: `${CAUSE_TEXT[cause]}：${title}`, next };
}
