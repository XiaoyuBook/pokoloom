import type { Triple } from "./api";

export const count = (value: number | string): string => BigInt(value).toLocaleString("zh-CN");
export const size = (value: Triple): string => value.map(count).join(" × ");
export const position = (value: Triple): string => value.map(count).join(", ");
