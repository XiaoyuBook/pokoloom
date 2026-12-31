/** 界面与后端之间的接口。键盘和鼠标都由后端处理，界面只显示状态、转达用户的选择，见 README。 */

export const CONTROLLER_BUTTONS = [
  "up", "down", "left", "right",
  "a", "b", "x", "y",
  "l", "r", "zl", "zr",
  "minus", "plus", "home", "capture", "c",
  "ls", "rs",
  "leftSl", "leftSr", "rightSl", "rightSr",
] as const;
export type ControllerButton = (typeof CONTROLLER_BUTTONS)[number];
export type StickSide = "left" | "right";
/** `pointer` 为鼠标模式：设备接受相对位移。 */
export type ControlMode = "gamepad" | "pointer";

/** -1 到 1，右、上为正。 */
export interface StickPosition {
  readonly x: number;
  readonly y: number;
}

/** 最后写给设备的输入，不代表游戏已经收到。 */
export interface HeldInput {
  readonly buttons: readonly ControllerButton[];
  readonly sticks: Readonly<Record<StickSide, StickPosition>>;
  /** 主机的指针可能休眠了，要先晃动一下才会跟着动。 */
  readonly pointerAsleep: boolean;
}

export interface DeviceCapabilities {
  readonly buttons: readonly ControllerButton[];
  readonly modes: readonly ControlMode[];
  /** 不支持的按键或模式为什么不能用，直接显示给用户。 */
  readonly unsupportedReason?: string;
  /** 为 true 时，断线后设备会一直按着最后的键，只有断电才能松开。 */
  readonly holdsOnLinkLoss?: boolean | undefined;
}

export interface ControllerDevice {
  /** 设备类型名称，如「TwinJoy」。不得包含地址、串口号或配对信息。 */
  readonly name: string;
  readonly detail: string;
  /** 为 true 时界面始终标注「模拟设备」。 */
  readonly simulated: boolean;
  readonly capabilities: DeviceCapabilities;
}

/**
 * 归中结果，与 `input_port::StopResult` 一一对应：
 * - `firmwareProcessed`：固件已处理松键。不代表游戏已收到。
 * - `hostWritten`：只确认指令已写出。
 * - `unconfirmed`：写入失败、超时或已断线，设备可能仍按着键。
 */
export type StopResult = "firmwareProcessed" | "hostWritten" | "unconfirmed";

export interface ReleaseReport {
  readonly generation: number;
  readonly cause: "emergencyStop" | "disconnect" | "linkLost";
  readonly result: StopResult;
  /** 这台设备断线后是否会一直按着最后的键。 */
  readonly holdsOnLinkLoss?: boolean | undefined;
}

/** `stopped`：急停流程已走完，须重新连接才能继续控制。它本身不表示设备已松键。 */
export type ConnectionPhase = "disconnected" | "connecting" | "connected" | "stopped";

export interface ControllerState {
  readonly connection: ConnectionPhase;
  /** 连接代数。每次成功连接都必须递增。 */
  readonly generation: number;
  /** 正在切换模式或执行设备操作，期间不接受输入。 */
  readonly operating: boolean;
  /** 自动施工正在使用设备。 */
  readonly occupied: boolean;
  readonly mode: ControlMode;
  /** 当前选定的设备；没有选定时为 null。 */
  readonly device: ControllerDevice | null;
  /** 最近一次连接结束时的归中结果。 */
  readonly release: ReleaseReport | null;
  /** 连接失败或中断的原因，直接显示给用户。 */
  readonly error: string | null;
}

export interface ControllerClient {
  /** 返回最近一次收到的状态。状态不变时返回同一个对象。 */
  getState(): ControllerState;
  subscribe(listener: () => void): () => void;
  /** 每秒可能变化几十次，与上面的状态分开订阅。没有连接时为 null。 */
  getHeld(): HeldInput | null;
  subscribeHeld(listener: () => void): () => void;
  /**
   * 请求连接当前选定的设备。返回时已经受理，状态至少是 `connecting`，有没有连上看状态；没有受理就抛出异常。
   * 每次连上代数都递增，且设备处于中立状态。
   */
  connect(mode: ControlMode): Promise<void>;
  /** 保持连接切换模式。后端先松开全部输入，期间 `operating` 为 true。 */
  setMode(mode: ControlMode): Promise<void>;
  /** 松键归中后断开。 */
  disconnect(): Promise<void>;
  /** 任何时候都可调用，重复调用无副作用。设备还没有打开过时返回 null。 */
  emergencyStop(): Promise<StopResult | null>;
}

// ---- 悬浮手柄 ----

/** 电脑的键盘和鼠标此刻归谁：都归电脑，键盘归主机，或键盘和鼠标都归主机。 */
export type Grab = "paused" | "keys" | "all";

/**
 * 不是用户自己要求的变化，要说明原因：
 * - `elevated`：前台窗口以管理员身份运行，Windows 不让别的程序看到它的输入。
 * - `away`：用户不在这个桌面：锁屏、断开远程桌面，或系统的权限提示等。
 * - `lost`：系统不再把事件交给我们，或后端处理输入时出了错。
 * - `operating`：切换模式、主机操作，或弹出了对话框。
 * - `windowSilent`：悬浮窗没有回应。
 * - `mouseIdle`：鼠标很久没动，已经还给电脑，键盘仍归主机。
 */
export type PadNotice =
  | "elevated" | "away" | "lost" | "notConnected" | "operating" | "occupied" | "windowSilent" | "typing" | "mouseIdle";

export interface PadState {
  readonly open: boolean;
  readonly grab: Grab;
  readonly notice: PadNotice | null;
  /** 正按着 Esc。不到一秒松手就关闭悬浮窗，按满一秒就急停。 */
  readonly stopping: boolean;
  /** 鼠标归主机期间一共移动了多少，右、下为正。 */
  readonly moved: { readonly x: number; readonly y: number };
}

/** 悬浮窗能做的事。失败的原因都会出现在状态里，不抛出异常。 */
export interface PadClient {
  /** 状态不变时返回同一个对象。 */
  getState(): PadState;
  subscribe(listener: () => void): () => void;
  /** 只在用户明确要求时调用。 */
  enter(grab: Grab): void;
  /** 拖动窗口：先以 `true` 记下起点，之后每次移到光标现在的位置。 */
  drag(start: boolean): void;
  /** 回到初始位置。 */
  reset(): void;
  close(): void;
  /** 打开主窗口。 */
  showMain(): void;
}
