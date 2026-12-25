import { useState } from "react";
import type { CatalogEntry, CatalogView } from "../api";
import { ComingSoon } from "../components/ComingSoon";
import { FileOpener } from "../components/FileOpener";
import { count, size } from "../format";
import { acquisitionLabel, verificationLabel } from "../messages";
import type { WorkspaceState } from "../useWorkspace";

const PAGE = 200;

export function MaterialsPage({ files }: { files: WorkspaceState }) {
  const { catalog } = files.workspace;
  return (
    <>
      <FileOpener kind="catalog" files={files} />
      {catalog ? (
        // 换目录后从头开始查找。
        <Entries key={`${catalog.fileName} ${catalog.catalogId} ${catalog.catalogVersion}`} catalog={catalog} />
      ) : (
        <p className="pl-app-empty">还没有打开素材目录。打开后，可以在这里按名称、分类或标识查找条目。</p>
      )}
      <ComingSoon
        title="背包盘点"
        plans={["记录背包和仓库里的材料数量", "对照蓝图，列出还缺哪些材料", "查看哪些家具图纸还没有获得"]}
      />
    </>
  );
}

function Entries({ catalog }: { catalog: CatalogView }) {
  const [query, setQuery] = useState("");
  const [onlyPlaceable, setOnlyPlaceable] = useState(false);
  const [limit, setLimit] = useState(PAGE);
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  const found = catalog.entries.filter((e) => {
    if (onlyPlaceable && !e.placeable) return false;
    const text = [e.name, e.disambiguation, e.category, e.id].join(" ").toLowerCase();
    return words.every((word) => text.includes(word));
  });
  const placeables = catalog.entries.filter((e) => e.placeable).length;
  return (
    <section>
      <h2 className="pl-app-file">{catalog.fileName}</h2>
      <p>
        <code>{catalog.catalogId}</code>，版本 {catalog.catalogVersion}。{count(placeables)} 种可摆放物件，
        {count(catalog.entries.length - placeables)} 种物品，{count(catalog.recipeCount)} 条配方。
      </p>
      <div className="pl-app-filter">
        <label>
          查找
          <input
            type="search"
            value={query}
            placeholder="名称、分类或标识"
            onChange={(event) => {
              setQuery(event.target.value);
              setLimit(PAGE);
            }}
          />
        </label>
        <label>
          <input
            type="checkbox"
            checked={onlyPlaceable}
            onChange={(event) => {
              setOnlyPlaceable(event.target.checked);
              setLimit(PAGE);
            }}
          />
          只看可摆放
        </label>
        <span role="status">{count(found.length)} 个结果</span>
      </div>
      {found.length === 0 ? (
        <p className="pl-app-empty">没有符合条件的条目，换个词试试。</p>
      ) : (
        <div className="pl-app-scroll" tabIndex={0} role="region" aria-label="素材条目">
          <table className="pl-app-table">
            <thead>
              <tr>
                <th scope="col">名称</th>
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
              {found.slice(0, limit).map((e) => (
                <tr key={e.id}>
                  <th scope="row">
                    {e.name}
                    {e.disambiguation && `（${e.disambiguation}）`} <code>{e.id}</code>
                  </th>
                  <td>{e.category ?? "未分类"}</td>
                  <td className="pl-app-num">{e.placeable ? size(e.placeable.size) : "不可摆放"}</td>
                  <td>{acquisitionLabel(e.acquisitionStatus)}</td>
                  <td>{e.placeable && verificationLabel(e.placeable.verification)}</td>
                  <td>{e.placeable && autoBuildLabel(e.placeable)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      {found.length > limit && (
        <button type="button" className="pl-app-button" onClick={() => setLimit(limit + PAGE)}>
          再显示 {count(Math.min(PAGE, found.length - limit))} 条
        </button>
      )}
    </section>
  );
}

/** 样本声明只供离线测试，不能写成可以自动施工。 */
function autoBuildLabel(p: NonNullable<CatalogEntry["placeable"]>): string {
  if (!p.autoBuildSupported) return "未开放";
  return p.verification === "hardware_l4" ? "数据已开放" : "仅离线测试";
}
