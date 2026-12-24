/**
 * 虚拟手柄与后端之间的唯一接口。责任划分见 README「前端与 Rust 的责任」。
 */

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

/** 归一化坐标，-1 到 1，右、上为正。换算到设备单位由后端负责。 */
export interface StickPosition {
  readonly x: number;
  readonly y: number;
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

/**
 * 界面接管输入的凭据。后端每次发放时，原子地清空原有输入、作废旧凭据并记下续接点，
 * 因此旧界面、在途包或对话框弹出前还在路上的快照不会再生效。
 */
export interface InputAttachment {
  /** 提交时带上。每次发放都不同。 */
  readonly id: number;
  /** 同一次连接内，以下三项都要从这里继续，重新载入的界面不能从 0 开始。 */
  readonly seq: number;
  readonly lockId: number;
  readonly pointer: { readonly x: number; readonly y: number };
}

export interface ControllerState {
  readonly connection: ConnectionPhase;
  /** 连接代数。每次成功连接都必须递增。 */
  readonly generation: number;
  /** 只有已接管且可以输入时才有。`id` 变化时，前端丢弃旧输入，从续接点重新开始。 */
  readonly attachment: InputAttachment | null;
  /** 正在切换模式、执行设备操作或弹出模态框，期间不接受输入。 */
  readonly operating: boolean;
  /** 自动施工正在使用设备。 */
  readonly occupied: boolean;
  /** 设备上仍然生效的锁定编号。锁定有没有生效以它为准，快照被接受不算数。 */
  readonly locks: readonly number[];
  readonly mode: ControlMode;
  /** 当前选定的设备；没有选定时为 null。 */
  readonly device: ControllerDevice | null;
  /** 最近一次连接结束时的归中结果。 */
  readonly release: ReleaseReport | null;
  /** 连接失败或中断的原因，直接显示给用户。 */
  readonly error: string | null;
}

export interface LockedButton {
  /** 同一次锁定的编号不变。后端对同一编号只能缩短截止时间，不能延长。 */
  readonly id: number;
  readonly button: ControllerButton;
  readonly remainingMs: number;
}

/** 某一时刻的完整输入。后到的快照整体覆盖先前的快照，漏收一份不影响最终状态。 */
export interface InputSnapshot {
  readonly generation: number;
  /** 当前凭据的编号。 */
  readonly attachment: number;
  /** 同一代内严格递增，重新接管后也不能变小。 */
  readonly seq: number;
  /** 正在按住、但没有锁定的按键。 */
  readonly buttons: readonly ControllerButton[];
  readonly locks: readonly LockedButton[];
  readonly sticks: Readonly<Record<StickSide, StickPosition>>;
  /**
   * 鼠标模式下本代连接以来的累计位移，右、下为正。减去上次消费的基准得到本次位移。
   * 除 `stale` 和 `detached` 外，被拒绝的位移视为已消费，不执行位移。
   */
  readonly pointer: { readonly x: number; readonly y: number };
  /** 界面是否不可见。此时浏览器会大幅放慢定时器，后端据此放宽判断界面失联的时间。 */
  readonly hidden: boolean;
}

/**
 * - `accepted`：快照已成为后端的当前输入。不代表设备或游戏已收到。
 * - `rejected`：快照未生效。
 *   - `notConnected`：非当前连接，不改变输出。
 *   - `operating`：正在切换模式、执行设备操作或弹窗封锁中。
 *   - `detached`：凭据已作废，不改变输出或续接点，由持有新凭据的界面负责输入。
 *   - `stale`：同代 seq <= 已消费上界，优先于 `busy` 判定，不归中、不续期、不改变基准，可附带最新上界。
 *   - `busy`：自动施工占用设备，须同步消费序号和位移基准，清空手动输入和锁定。
 *   - `oppositeDirections`：同时按住了相反的方向，而设备表示不了，须清空全部手动输入和锁定。
 *   - `invalid`：内容不合法或设备不支持，须清空全部手动输入和锁定。
 */
export type SubmitResult =
  | { readonly status: "accepted" }
  | { readonly status: "rejected"; readonly reason: "stale"; readonly lastSeq?: number }
  | {
      readonly status: "rejected";
      readonly reason: "notConnected" | "busy" | "operating" | "detached" | "oppositeDirections" | "invalid";
    };

export interface ControllerClient {
  /** 返回最近一次收到的状态。状态不变时返回同一个对象。 */
  getState(): ControllerState;
  subscribe(listener: () => void): () => void;
  /** 仅本次调用成功建立并发布中立的新代 connected 后才 resolve；失败、取消或被覆盖必须 reject。 */
  connect(mode: ControlMode): Promise<void>;
  /** 保持连接切换模式。后端先松开全部输入，期间 `operating` 为 true。 */
  setMode(mode: ControlMode): Promise<void>;
  /** 松键归中后断开。 */
  disconnect(): Promise<void>;
  /** 抛出异常表示结果不明，前端会清空输入、重新申请凭据并提交中立快照，直到被接受。 */
  submit(snapshot: InputSnapshot): Promise<SubmitResult>;
  /** 原子清空后端手动输入、作废旧凭据并换发新凭据，使旧在途包不能再改动位移基准。 */
  reattach(): Promise<void>;
  /** 不经过普通输入队列，任何时候都可调用，重复调用无副作用。 */
  emergencyStop(): Promise<StopResult | null>;
}

/** 前端在有输入时重发快照的间隔。 */
export const HEARTBEAT_MS = 100;
/** 后端超过这个时间没收到新快照，就必须松开未锁定的按键并让摇杆归中。 */
export const INPUT_TTL_MS = 500;
/** 任何一次锁定的硬上限，前后端都要执行。 */
export const MAX_LOCK_MS = 10 * 60_000;
