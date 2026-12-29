import type { BlueprintView, CatalogView, Check, Issue } from "../api";
import { count } from "../format";
import { issueMessage, levelMessage, limitMessage, pathLabel } from "../messages";

const SHOWN_PER_CODE = 20;

/** 校验结论。结论和错误全部来自 Rust 端，这里只排版。 */
export function CheckReport({ plan, catalog }: { plan: BlueprintView; catalog: CatalogView | null }) {
  const { check } = plan;
  if (check.state === "not_checked") {
    return (
      <>
        <p className="pl-app-verdict" data-tone="plan">
          尚未校验
        </p>
        <p>
          先打开这份蓝图所用的素材目录 <code>{plan.catalogId}</code>（{plan.catalogVersion}），打开后自动校验。
        </p>
      </>
    );
  }
  // 这两项已在结论和目录说明里写明，不再重复。
  const limits = check.reasons.filter((r) => r !== "invalid_blueprint" && r !== "catalog_ref_mismatch");
  return (
    <>
      <Verdict check={check} />
      {!check.catalogMatches && (
        <p>
          蓝图需要 <code>{plan.catalogId}</code>（{plan.catalogVersion}），当前打开的是{" "}
          <code>{catalog?.catalogId}</code>（{catalog?.catalogVersion}）。只检查了结构，没有核对物件的尺寸、角度和涂装。
        </p>
      )}
      {check.errorCount === 0 && check.catalogMatches && <p>{levelMessage(check.level)}</p>}
      <IssueList issues={check.errors} truncated={check.errorCount > check.errors.length} />
      {check.errorCount > check.errors.length && (
        <p className="pl-app-hint">
          只列出前 {count(listed(check.errors))} 处，共 {count(check.errorCount)} 处。
        </p>
      )}
      {limits.length > 0 && (
        <>
          <h3>施工限制</h3>
          <ul className="pl-app-list">
            {limits.map((reason) => (
              <li key={reason}>{limitMessage(reason)}</li>
            ))}
          </ul>
        </>
      )}
    </>
  );
}

/** 真正列出来的有几处。后端每种错误会多给一处，用来表示后面还有。 */
const listed = (issues: Issue[]) =>
  [...Map.groupBy(issues, (issue) => issue.code).values()]
    .reduce((sum, group) => sum + Math.min(group.length, SHOWN_PER_CODE), 0);

function Verdict({ check }: { check: Extract<Check, { state: "checked" }> }) {
  const [tone, text] =
    check.errorCount > 0
      ? ["danger", `发现 ${count(check.errorCount)} 处错误${check.catalogMatches ? "" : "，且未完整校验"}`]
      : check.catalogMatches
        ? ["ok", "没有发现错误"]
        : ["plan", "未完整校验"];
  return (
    <p className="pl-app-verdict" data-tone={tone}>
      {text}
    </p>
  );
}

function IssueList({ issues, truncated }: { issues: Issue[]; truncated: boolean }) {
  const groups = Map.groupBy(issues, (issue) => issue.code);
  return [...groups].map(([code, group]) => {
    const message = issueMessage(code);
    return (
      <div className="pl-app-problem" key={code}>
        <p>
          <strong>{message.title}</strong>
        </p>
        <p>{message.fix}</p>
        <ul className="pl-app-list">
          {group.slice(0, SHOWN_PER_CODE).map((issue, i) => (
            <li key={i}>
              {pathLabel(issue.path)}
              <details>
                <summary>技术信息</summary>
                <code>
                  {code} {issue.path}：{issue.detail}
                </code>
              </details>
            </li>
          ))}
        </ul>
        {group.length > SHOWN_PER_CODE && (
          <p className="pl-app-hint">
            {truncated
              ? "另有更多同类错误。"
              : `另有 ${count(group.length - SHOWN_PER_CODE)} 处同类错误。`}
          </p>
        )}
      </div>
    );
  });
}
