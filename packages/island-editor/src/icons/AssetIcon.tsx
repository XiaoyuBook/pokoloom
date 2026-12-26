import { type ReactNode, useCallback, useSyncExternalStore } from "react";
import type { IconState, IconStore } from "../core";

const NONE: IconState = { status: "missing", reason: null };

interface Props {
  icons: IconStore | null;
  assetKey: string;
  /** 没有图标或图标不能用时的默认外观。 */
  children: ReactNode;
}

/** 显示期间占用一个图标，移出画面后归还。图标只作装饰，名称由旁边的文字给出。 */
export function AssetIcon({ icons, assetKey, children }: Props) {
  const subscribe = useCallback(
    (notify: () => void) => icons?.acquire(assetKey, notify) ?? (() => {}),
    [icons, assetKey],
  );
  const state = useSyncExternalStore(subscribe, () => icons?.peek(assetKey) ?? NONE);
  if (state.status === "missing") {
    if (state.reason === null) return children;
    return (
      <span title={`图标不能用：${state.reason}`} style={{ display: "contents" }}>
        {children}
      </span>
    );
  }
  if (state.status === "loading") return <span className="pl-asset-icon" />;
  return (
    <img
      className="pl-asset-icon"
      src={state.url}
      alt=""
      draggable={false}
      onError={() => icons?.reject(assetKey, state.url)}
    />
  );
}
