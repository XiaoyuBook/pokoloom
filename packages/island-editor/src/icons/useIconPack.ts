import { useEffect, useState } from "react";
import { type AssetPackSource, IconStore, messageOf, readPack } from "../core";

export type IconPack =
  | { readonly status: "none"; readonly icons: null }
  | { readonly status: "loading"; readonly icons: null }
  /** `icons` 为 null 时是贴图与模型的素材包，没有图标。 */
  | { readonly status: "ready"; readonly name: string; readonly icons: IconStore | null }
  | { readonly status: "failed"; readonly message: string; readonly icons: null };

const NONE: IconPack = { status: "none", icons: null };
const LOADING: IconPack = { status: "loading", icons: null };

/** 从素材包里取图标。换素材包或离开页面时释放全部图标。 */
export function useIconPack(source: AssetPackSource | null): IconPack {
  const [opened, setOpened] = useState<{ source: AssetPackSource; pack: IconPack } | null>(null);
  useEffect(() => {
    if (!source) return;
    let icons: IconStore | null = null;
    let stale = false;
    readPack(source).then(
      (contents) => {
        if (stale) return;
        if (contents.kind === "icons") icons = new IconStore(source, contents.manifest);
        setOpened({ source, pack: { status: "ready", name: contents.manifest.name, icons } });
      },
      (error: unknown) => {
        if (stale) return;
        setOpened({ source, pack: { status: "failed", message: messageOf(error), icons: null } });
      },
    );
    return () => {
      stale = true;
      setOpened(null);
      icons?.dispose();
    };
  }, [source]);
  if (!source) return NONE;
  // 刚换素材包的那一次渲染里，状态还是上一个的。
  return opened?.source === source ? opened.pack : LOADING;
}
