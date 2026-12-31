import { useEffect, useState } from "react";
import type { BlueprintView, CatalogView, PartKind } from "../api";
import { CheckReport } from "../components/CheckReport";
import { FileOpener } from "../components/FileOpener";
import { PlanDrawing } from "../components/PlanDrawing";
import { Fold, Letter } from "../desk/Letter";
import { count, position, size } from "../format";
import type { WorkspaceState } from "../useWorkspace";

const KINDS: Record<PartKind, string> = {
  fill: "填充",
  entity: "物件",
  zone_keep: "保留区",
  zone_place: "可摆放区",
  zone_must_be_empty: "须为空区",
};

interface Props {
  files: WorkspaceState;
  plan: BlueprintView;
  catalog: CatalogView | null;
  onClose: () => void;
}

/** 蓝图文件里的内容：分层平面图、校验结果、材料数量和明细。 */
export function DrawingSheet({ files, plan, catalog, onClose }: Props) {
  const needsCatalog = plan.check.state === "not_checked" || !plan.check.catalogMatches;
  return (
    <Letter
      wide
      from="plan"
      title={plan.fileName}
      onClose={onClose}
      cover={files.unsaved && <p>岛上有没保存的改动。这里是文件里的内容，保存后会更新。</p>}
    >
      <div className="pl-app-review pl-fold">
        <PlanDrawing plan={plan} />
        <div>
          <section>
            <h3>校验</h3>
            <CheckReport plan={plan} catalog={catalog} />
            {needsCatalog && <FileOpener kind="catalog" files={files} />}
          </section>
          <Materials plan={plan} />
        </div>
      </div>
      <Parts plan={plan} />
    </Letter>
  );
}

const PAGE = 50;

function Materials({ plan }: { plan: BlueprintView }) {
  const { materials, materialCount, check } = plan;
  const [page, setPage] = useState(0);
  const pages = Math.max(1, Math.ceil(materials.length / PAGE));
  // 换了内容就从第一页看起。覆盖保存后文件名不变，所以按整份内容判断。
  useEffect(() => setPage(0), [plan]);
  const at = Math.min(page, pages - 1);
  const rows = materials.slice(at * PAGE, (at + 1) * PAGE);
  const invalid = check.state === "checked" && check.errorCount > 0;
  return (
    <section>
      <h3>材料数量</h3>
      {materials.length === 0 ? (
        <p className="pl-app-hint">这份蓝图没有要摆放的物件。</p>
      ) : (
        <>
          <table className="pl-app-table">
            <thead>
              <tr>
                <th scope="col">物件</th>
                <th scope="col" className="pl-app-num">
                  数量
                </th>
              </tr>
            </thead>
            <tbody>
              {rows.map((m) => (
                <tr key={m.placeableId}>
                  <th scope="row">
                    {m.name ?? "名称未知"} <code>{m.placeableId}</code>
                  </th>
                  <td className="pl-app-num">{count(m.quantity)}</td>
                </tr>
              ))}
            </tbody>
          </table>
          {pages > 1 && (
            <nav className="pl-app-actions" aria-label="材料分页">
              <button type="button" className="pl-button" disabled={at === 0} onClick={() => setPage(at - 1)}>
                上一页
              </button>
              <span>
                第 {at + 1} / {pages} 页
              </span>
              <button type="button" className="pl-button" disabled={at + 1 >= pages} onClick={() => setPage(at + 1)}>
                下一页
              </button>
            </nav>
          )}
          <p className="pl-app-hint">
            {materialCount > materials.length && `材料过多，仅显示前 ${materials.length} 项。`}
            {invalid && "蓝图有错误，数量仅供参考。"}只统计直接摆放的物件，不含制作它们的原料。
          </p>
        </>
      )}
    </section>
  );
}

function Parts({ plan }: { plan: BlueprintView }) {
  const total = plan.fillCount + plan.entityCount + plan.zoneCount;
  if (total === 0) return null;
  return (
    <Fold title="明细">
      <p>
        {count(plan.fillCount)} 处填充，{count(plan.entityCount)} 个物件，{count(plan.zoneCount)}{" "}
        个区域。坐标和尺寸依次为 x、y、z，单位为格。
      </p>
      <div className="pl-app-scroll" tabIndex={0} role="region" aria-label="蓝图明细">
        <table className="pl-app-table">
          <thead>
            <tr>
              <th scope="col">编号</th>
              <th scope="col">类型</th>
              <th scope="col">内容</th>
              <th scope="col" className="pl-app-num">
                位置
              </th>
              <th scope="col" className="pl-app-num">
                尺寸
              </th>
              <th scope="col" className="pl-app-num">
                角度
              </th>
            </tr>
          </thead>
          <tbody>
            {plan.parts.map((p, i) => (
              <tr key={i}>
                <th scope="row">{p.label}</th>
                <td>{KINDS[p.kind]}</td>
                <td>{p.name ?? p.placeableId ?? ""}</td>
                <td className="pl-app-num">{position(p.min)}</td>
                <td className="pl-app-num">{p.size ? size(p.size) : "未知"}</td>
                <td className="pl-app-num">{p.rotationDeg === null ? "" : `${p.rotationDeg}°`}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {total > plan.parts.length && (
        <p className="pl-app-hint">
          只列出前 {count(plan.parts.length)} 处，共 {count(total)} 处。
        </p>
      )}
    </Fold>
  );
}
