import { AssetIcon, Footprint, useIconPack, useVisibleRows } from "@pokoloom/island-editor/icons";
import type { IconPack } from "@pokoloom/island-editor/icons";
import { useMemo, useState } from "react";
import type { CatalogEntry, CatalogView } from "../api";
import { ComingSoon } from "../components/ComingSoon";
import { FileOpener } from "../components/FileOpener";
import { PackOpener } from "../components/PackOpener";
import { count, size } from "../format";
import { acquisitionLabel, verificationLabel } from "../messages";
import type { WorkspaceState } from "../useWorkspace";

/** 与 styles.css 里 `.pl-app-entries` 的行高一致。 */
const ROW = 53;
const UNSORTED = "未分类";

export function MaterialsPage({ files }: { files: WorkspaceState }) {
  const { catalog } = files.workspace;
  const pack = useIconPack(files.assetPack);
  return (
    <>
      <FileOpener kind="catalog" files={files} />
      <PackOpener files={files}>
        <PackStatus pack={pack} />
      </PackOpener>
      {catalog ? (
        // 换目录后从头开始查找。
        <Entries
          key={`${catalog.fileName} ${catalog.catalogId} ${catalog.catalogVersion}`}
          catalog={catalog}
          icons={pack.icons}
        />
      ) : (
        <p className="pl-app-empty">还没有打开素材目录。打开后，可以在这里按名称、分类或编号查找条目。</p>
      )}
      <ComingSoon
        title="背包盘点"
        plans={["记录背包和仓库里的材料数量", "对照蓝图，列出还缺哪些材料", "查看哪些家具图纸还没有获得"]}
      />
    </>
  );
}

function PackStatus({ pack }: { pack: IconPack }) {
  if (pack.status === "none") {
    return <p className="pl-app-hint">素材包提供图标、贴图或模型，只在本机读取。不选也能使用全部功能。</p>;
  }
  if (pack.status === "loading") return <p className="pl-app-hint">正在读取素材包…</p>;
  if (pack.status === "failed") return <p>素材包没有载入：{pack.message}。</p>;
  return (
    <p>
      素材包「<span className="pl-app-file">{pack.name}</span>」
      {pack.icons ? "提供图标。" : "提供贴图和模型，在岛屿沙盘里显示。"}
    </p>
  );
}

function Entries({ catalog, icons }: { catalog: CatalogView; icons: IconPack["icons"] }) {
  const [query, setQuery] = useState("");
  const [category, setCategory] = useState("");
  const [onlyPlaceable, setOnlyPlaceable] = useState(false);
  const { entries } = catalog;
  const { categories, placeables } = useMemo(() => {
    const sizes = Map.groupBy(entries, (e) => e.category ?? UNSORTED);
    return {
      categories: [...sizes].map(([name, items]) => ({ name, total: items.length })),
      placeables: entries.filter((e) => e.placeable).length,
    };
  }, [entries]);
  const found = useMemo(() => {
    const words = query.toLowerCase().split(/\s+/).filter(Boolean);
    return entries.filter((e) => {
      if (onlyPlaceable && !e.placeable) return false;
      if (category && (e.category ?? UNSORTED) !== category) return false;
      const text = [e.name, e.disambiguation, e.category, e.id].join(" ").toLowerCase();
      return words.every((word) => text.includes(word));
    });
  }, [entries, query, category, onlyPlaceable]);
  const rows = useVisibleRows(found.length, ROW);
  const restart = () => rows.reveal(0);

  return (
    <section>
      <h2 className="pl-app-file">{catalog.fileName}</h2>
      <p>
        <code>{catalog.catalogId}</code>，版本 {catalog.catalogVersion}。{count(placeables)} 种可摆放物件，
        {count(entries.length - placeables)} 种物品，{count(catalog.recipeCount)} 条配方。
      </p>
      <div className="pl-app-filter">
        <label>
          查找
          <input
            type="search"
            value={query}
            placeholder="名称、分类或编号"
            onChange={(event) => {
              setQuery(event.target.value);
              restart();
            }}
          />
        </label>
        <label>
          分类
          <select
            value={category}
            onChange={(event) => {
              setCategory(event.target.value);
              restart();
            }}
          >
            <option value="">全部</option>
            {categories.map(({ name, total }) => (
              <option key={name} value={name}>
                {name}（{count(total)}）
              </option>
            ))}
          </select>
        </label>
        <label>
          <input
            type="checkbox"
            checked={onlyPlaceable}
            onChange={(event) => {
              setOnlyPlaceable(event.target.checked);
              restart();
            }}
          />
          只看可摆放
        </label>
        <span role="status">{count(found.length)} 个结果</span>
      </div>
      {found.length === 0 ? (
        <p className="pl-app-empty">没有符合条件的条目，换个词试试。</p>
      ) : (
        <div
          ref={rows.ref}
          className="pl-app-scroll pl-app-entries"
          tabIndex={0}
          role="region"
          aria-label="素材条目"
        >
          <table className="pl-app-table" aria-rowcount={found.length + 1}>
            <thead>
              <tr aria-rowindex={1}>
                <th scope="col">名称和编号</th>
                <th scope="col">分类</th>
                <th scope="col" className="pl-app-num">
                  尺寸（宽 × 高 × 深）
                </th>
                <th scope="col">获取方式</th>
                <th scope="col">核验</th>
                <th scope="col">自动施工</th>
              </tr>
            </thead>
            <tbody>
              <Gap rows={rows.first} />
              {found.slice(rows.first, rows.end).map((e, i) => (
                <tr key={e.id} aria-rowindex={rows.first + i + 2}>
                  <th scope="row">
                    <span className="pl-app-entry">
                      {icons && (
                        <AssetIcon icons={icons} assetKey={e.assetKey}>
                          {e.placeable ? (
                            <Footprint size={{ x: e.placeable.size[0], z: e.placeable.size[2] }} />
                          ) : (
                            <span className="pl-asset-icon pl-app-no-icon" />
                          )}
                        </AssetIcon>
                      )}
                      <span className="pl-app-entry-name" title={fullName(e)}>
                        {fullName(e)}
                      </span>{" "}
                      <code>{e.id}</code>
                    </span>
                  </th>
                  <td>{e.category ?? UNSORTED}</td>
                  <td className="pl-app-num">{e.placeable ? size(e.placeable.size) : "不可摆放"}</td>
                  <td>{acquisitionLabel(e.acquisitionStatus)}</td>
                  <td>{e.placeable && verificationLabel(e.placeable.verification)}</td>
                  <td>{e.placeable && autoBuildLabel(e.placeable)}</td>
                </tr>
              ))}
              <Gap rows={found.length - rows.end} />
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}

const fullName = (e: CatalogEntry) => (e.disambiguation ? `${e.name}（${e.disambiguation}）` : e.name);

/** 没有渲染的行留出同样的高度，滚动条长度才正确。 */
function Gap({ rows }: { rows: number }) {
  if (rows === 0) return null;
  return (
    <tr aria-hidden="true">
      <td className="pl-app-gap" colSpan={6} style={{ height: rows * ROW }} />
    </tr>
  );
}

/** 样本声明只供离线测试，不能写成可以自动施工。 */
function autoBuildLabel(p: NonNullable<CatalogEntry["placeable"]>): string {
  if (!p.autoBuildSupported) return "未开放";
  return p.verification === "hardware_l4" ? "数据已开放" : "仅离线测试";
}
