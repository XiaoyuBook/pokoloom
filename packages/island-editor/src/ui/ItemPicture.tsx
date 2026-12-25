import { useCallback, useSyncExternalStore } from "react";
import type { IconStore, Placeable } from "../core";
import { AssetIcon, Footprint } from "../icons";
import type { IslandView } from "../render/IslandView";

interface Props {
  placeable: Placeable;
  icons: IconStore | null;
  /** 三维画面不可用时为 null。 */
  view: IslandView | null;
}

/** 物件的样子：先用图标，没有图标就用三维缩略图，都没有时画出占地。只作装饰，名称由旁边的文字给出。 */
export function ItemPicture({ placeable, icons, view }: Props) {
  return (
    <AssetIcon icons={icons} assetKey={placeable.assetKey}>
      <Portrait placeable={placeable} view={view} />
    </AssetIcon>
  );
}

function Portrait({ placeable, view }: Omit<Props, "icons">) {
  const subscribe = useCallback(
    (notify: () => void) => view?.portraits.acquire(placeable, notify) ?? (() => {}),
    [view, placeable],
  );
  const url = useSyncExternalStore(subscribe, () => view?.portraits.peek(placeable.id) ?? null);
  if (url === null) return <Footprint size={placeable.size} />;
  return <img className="pl-asset-icon" src={url} alt="" draggable={false} />;
}
