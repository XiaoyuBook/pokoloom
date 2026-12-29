import type { Grab, PadNotice, PadState, ReleaseReport, StopResult } from "./client.ts";
import type { SessionView } from "./session.ts";

/** 连接、急停和悬浮手柄的措辞。主窗口和悬浮窗都用它，说法才会一致。 */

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

export function describeConnection({ controller, stop }: SessionView): ConnectionSummary {
  // 急停之后连接可能仍在，但必须重新连接才能继续。
  const { connection, occupied } = controller;
  const state = connection !== "connected" ? connection : stop !== null ? "stopped" : occupied ? "occupied" : connection;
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
export function describeStop({ controller, stop }: SessionView): StopReport | null {
  if (stop === null) return null;
  if (stop.phase === "pending") {
    return { result: "pending", title: "急停：正在等待设备回应", next: "还不能确定按键已松开。" };
  }
  const { cause, result, holdsOnLinkLoss } = stop;
  if (cause === "disconnect" && result === "firmwareProcessed") return null;
  if (result === null) {
    // 又在连接了，再说「已取消」会像是这一次也被取消。
    if (controller.connection === "connecting") return null;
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

export interface PadReport {
  /** 键盘和鼠标此刻归谁，或设备正在忙什么。 */
  readonly label: string;
  /** 接下来能做什么，没有就为空。 */
  readonly hint: string;
  /** 左键单击悬浮窗时做什么。与 `hint` 在一处决定，说的和做的才会一致。 */
  readonly click: Grab | "showMain" | null;
  /** 不能操作时说明原因和办法。`alarm` 表示设备可能还按着键。 */
  readonly card: { readonly title: string; readonly next: string; readonly alarm: boolean } | null;
}

/** 只说键盘和鼠标归谁。按键松没松开要由固件回报，这里不作断言。 */
const NOTICE_TEXT: Record<Exclude<PadNotice, "mouseIdle">, { title: string; next: string }> = {
  elevated: {
    title: "收不到键盘了",
    next: "前台窗口有管理员权限，Windows 不让 PokoLoom 收到按键。换个窗口再单击继续，或以管理员身份重开 PokoLoom。",
  },
  away: { title: "键鼠已还给电脑", next: "刚才锁屏、断开了远程桌面，或切到了权限提示等系统画面。回来后单击继续。" },
  lost: { title: "键鼠已还给电脑", next: "PokoLoom 收不到键盘和鼠标了。单击继续；反复出现的话，请退出 PokoLoom 重新打开。" },
  notConnected: { title: "设备重新连上了", next: "刚才按着的键要重新按。单击继续。" },
  operating: { title: "键鼠已还给电脑", next: "刚才在切换模式、操作主机，或打开了对话框。单击继续。" },
  occupied: { title: "自动施工停下了", next: "现在可以手动操作。单击继续。" },
  windowSilent: { title: "悬浮窗刚才没有响应", next: "键鼠已还给电脑。单击继续。" },
  typing: { title: "正在主窗口里用键盘", next: "键盘已还给电脑。用完后单击继续。" },
};

/** 悬浮手柄该显示什么。`asleep` 表示主机的指针可能休眠了。 */
export function describePad(
  view: SessionView,
  { grab, notice, stopping }: Pick<PadState, "grab" | "notice" | "stopping">,
  asleep: boolean,
): PadReport {
  const { connection, operating, occupied, mode, error } = view.controller;
  const say = (label: string, hint = "", click: PadReport["click"] = null, card: PadReport["card"] = null) => ({
    label, hint, click, card,
  });

  const stop = describeStop(view);
  if (view.stop?.phase === "pending") return say("正在急停", "", null, stop && { ...stop, alarm: false });
  const ended = stop && { title: stop.title, next: stop.next, alarm: stop.result === "unconfirmed" };
  // 重新连接期间，急停的结果还在。
  if (connection === "connecting") return say("正在连接", "", null, ended);
  // 急停之后连接可能仍在，但必须重新连接才能继续。
  if (connection !== "connected" || view.stop !== null) {
    const label = connection === "disconnected" ? "未连接" : "已急停";
    const card = ended ?? { title: label, next: error ?? "到主窗口重新连接。", alarm: false };
    return say(label, "单击打开主窗口", "showMain", card);
  }
  if (stopping) return say("按住急停", "松手关闭");
  if (operating) return say("设备处理中", "请稍候");
  if (occupied) {
    const next = "停下自动施工后才能手动操作。";
    return say("自动施工中", "", null, { title: "自动施工正在使用设备", next, alarm: false });
  }
  const pointer = mode === "pointer";
  if (grab === "all") {
    return asleep ? say("晃一下鼠标", "唤醒主机指针") : say("键鼠归主机", "Tab 取回鼠标");
  }
  if (grab === "keys") {
    if (!pointer) return say("键盘归主机", "Esc 关闭", "paused");
    return say(notice === "mouseIdle" ? "鼠标已归还" : "键盘归主机", "Tab 交出鼠标", "all");
  }
  const card = notice && notice !== "mouseIdle" ? { ...NOTICE_TEXT[notice], alarm: false } : null;
  return pointer ? say("已暂停", "单击交出鼠标", "all", card) : say("已暂停", "单击继续", "keys", card);
}
