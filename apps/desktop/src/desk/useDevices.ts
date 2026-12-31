import { useSyncExternalStore } from "react";
import type { DeviceController, DeviceState } from "../api";

const never = () => () => {};
const NONE: DeviceState = { available: false, choice: null, chosen: false, view: null };
const none = () => NONE;

/** 选了什么设备、后端报告了什么。测试里只给会话时，什么都没有选。 */
export const useDevices = (devices: DeviceController | undefined): DeviceState =>
  useSyncExternalStore(devices?.subscribe ?? never, devices?.getDevices ?? none);
