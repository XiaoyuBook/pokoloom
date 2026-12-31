import { type AssetPackSource, type Catalog, type CatalogJson, readCatalog } from "../src";

export interface LocalData {
  readonly catalog: Catalog;
  readonly pack: AssetPackSource;
  /** 可以切换的几座岛，和现在看的是哪座。没有选时为 null，看 `default-island.json`。 */
  readonly islands: readonly { readonly id: string; readonly name: string }[];
  readonly island: string | null;
  /** 默认岛和自己的岛的文件内容，没有则为 null。 */
  readonly preset: string | null;
  readonly mine: string | null;
}

/** 本机的完整目录和图标，见 vite.config.ts。没有配置时为 null，演示页改用仓库里的样本。 */
export async function loadLocal(wanted: string | null): Promise<LocalData | null> {
  if (!import.meta.env.DEV) return null;
  const response = await fetch("/@local/catalog.json").catch(() => null);
  if (!response?.ok) return null;
  const text = async (name: string) => {
    const file = await fetch(`/@local/${name}`);
    return file.ok ? file.text() : null;
  };
  const islands = (await (await fetch("/@local/islands.json")).json()) as LocalData["islands"];
  const island = islands.some(({ id }) => id === wanted) ? wanted : null;
  return {
    islands,
    island,
    preset: await text(island ? `islands/${island}.json` : "default-island.json"),
    // 自己的数据只属于默认的那座岛，不能盖到别的岛上。
    mine: island ? null : await text("my-island.json"),
    catalog: readCatalog((await response.json()) as CatalogJson),
    pack: {
      async read(path) {
        const file = await fetch(`/@local/pack/${path}`);
        return file.ok ? file.blob() : null;
      },
    },
  };
}
