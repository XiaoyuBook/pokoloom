import type { BlueprintView, PartKind } from "../api";
import { CheckReport } from "../components/CheckReport";
import { FileOpener } from "../components/FileOpener";
import { PlanDrawing } from "../components/PlanDrawing";
import { count, position, size } from "../format";
import { href } from "../routes";
import type { WorkspaceState } from "../useWorkspace";
import { useEffect, useState } from "react";

const KINDS: Record<PartKind, string> = {
  fill: "填充",
  entity: "物件",
  zone_keep: "保留区",
  zone_place: "可摆放区",
  zone_must_be_empty: "须为空区",
};

export function BlueprintsPage({ files }: { files: WorkspaceState }) {
  const { catalog, blueprint: plan } = files.workspace;
  const unsaved = files.unsaved && (
    <p>
      <a href={href("island")}>岛屿沙盘</a>里有没保存的改动。
      {plan ? "这里显示的是文件里的内容，保存后会更新。" : "保存后会显示在这里。"}
    </p>
  );
  if (!plan) {
    return (
      <>
        <FileOpener kind="blueprint" files={files} />
        {unsaved}
        <p className="pl-app-empty">还没有打开蓝图。打开后，这里显示分层平面图、材料数量和校验结果。</p>
      </>
    );
  }
  const needsCatalog = plan.check.state === "not_checked" || !plan.check.catalogMatches;
  return (
    <>
      <FileOpener kind="blueprint" files={files} />
      {unsaved || (
        files.session && (
          <p>
            可以在<a href={href("island")}>岛屿沙盘</a>里编辑这份蓝图。
          </p>
        )
      )}
      <div className="pl-app-review">
        <PlanDrawing plan={plan} />
        <div>
          <section>
            <h2>校验</h2>
            <CheckReport plan={plan} catalog={catalog} />
            {needsCatalog && <FileOpener kind="catalog" files={files} />}
          </section>
          <Materials plan={plan} />
        </div>
      </div>
      <Parts plan={plan} />
    </>
  );
}

function Materials({ plan }: { plan: BlueprintView }) {
  const [page, setPage] = useState(0);
  const pageSize = 50;
  const pages = Math.max(1, Math.ceil(plan.materials.length / pageSize));
  // A new snapshot may keep the same file name (for example after saving over
  // the current file), so include the shape counts in the identity used to
  // reset pagination.  This prevents a stale page from rendering an empty
  // table when switching from a large blueprint to a short one.
  useEffect(
    () => setPage(0),
    [plan.fileName, plan.catalogId, plan.catalogVersion, plan.materialCount, plan.entityCount, plan.fillCount, plan.zoneCount],
  );
  useEffect(() => setPage((current) => Math.min(current, pages - 1)), [pages]);
  const rows = plan.materials.slice(page * pageSize, (page + 1) * pageSize);
  const invalid = plan.check.state === "checked" && plan.check.errorCount > 0;
  return (
    <section>
      <h2>材料数量</h2>
      {plan.materials.length === 0 ? (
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
            <nav aria-label="材料分页">
              <button type="button" disabled={page === 0} onClick={() => setPage((p) => p - 1)}>上一页</button>{" "}
              第 {page + 1} / {pages} 页
              <button type="button" disabled={page + 1 >= pages} onClick={() => setPage((p) => p + 1)}>下一页</button>
            </nav>
          )}
          <p className="pl-app-hint">
            {plan.materialCount > plan.materials.length && `材料过多，仅显示前 ${plan.materials.length} 项。`}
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
    <section>
      <h2>明细</h2>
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
    </section>
  );
}
