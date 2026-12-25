import { type AssetPackSource, type Catalog, type CatalogJson, readCatalog } from "../src";

/** 本机的完整目录和图标，见 vite.config.ts。没有配置时为 null，演示页改用仓库里的样本。 */
export async function loadLocal(): Promise<{ catalog: Catalog; pack: AssetPackSource } | null> {
  if (!import.meta.env.DEV) return null;
  const response = await fetch("/@local/catalog.json").catch(() => null);
  if (!response?.ok) return null;
  return {
    catalog: readCatalog((await response.json()) as CatalogJson),
    pack: {
      async read(path) {
        const file = await fetch(`/@local/pack/${path}`);
        return file.ok ? file.blob() : null;
      },
    },
  };
}
