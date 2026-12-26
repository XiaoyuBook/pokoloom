import type { Check } from "../api";
import { FileOpener } from "../components/FileOpener";
import { NoticeView } from "../components/NoticeView";
import { PackOpener } from "../components/PackOpener";
import { count } from "../format";
import { ROUTES, href } from "../routes";
import type { WorkspaceState } from "../useWorkspace";

export function HomePage({ files }: { files: WorkspaceState }) {
  const { catalog, blueprint } = files.workspace;
  const { restoreFailed } = files;
  const packNotice = files.notices.pack;
  return (
    <>
      <p className="pl-app-lead">
        在电脑上规划《Pokémon Pokopia》的海岛，以后再由它在主机上自动摆放方块。现在可以打开素材目录和蓝图，核对材料与错误，并在沙盘里编辑和保存。
      </p>
      <h2>核对一份蓝图</h2>
      <ol className="pl-app-steps">
        <li>
          <h3>素材目录</h3>
          {catalog ? (
            <p>
              <a className="pl-app-file" href={href("materials")}>
                {catalog.fileName}
              </a>
              ，{count(catalog.entries.length)} 个条目
            </p>
          ) : (
            <p>记录每种物件的尺寸、角度和配方，校验蓝图时要用到。</p>
          )}
          <FileOpener kind="catalog" files={files} />
          {/* 启动时没能恢复，要在第一眼看到的页面上说明。 */}
          {restoreFailed && <NoticeView notice={restoreFailed} what="没有恢复上次打开的内容" />}
          {(restoreFailed || (packNotice && packNotice.type !== "cancelled")) && <PackOpener files={files} />}
        </li>
        <li>
          <h3>蓝图</h3>
          {blueprint ? (
            <p>
              <a className="pl-app-file" href={href("blueprints")}>
                {blueprint.fileName}
              </a>
              ，{checkSummary(blueprint.check)}
            </p>
          ) : (
            <p>记录要摆放什么、放在哪里。</p>
          )}
          <FileOpener kind="blueprint" files={files} />
        </li>
      </ol>
      <h2>功能一览</h2>
      <table className="pl-app-table pl-app-features">
        <thead>
          <tr>
            <th scope="col">页面</th>
            <th scope="col">用途</th>
            <th scope="col">状态</th>
          </tr>
        </thead>
        <tbody>
          {ROUTES.filter((r) => r.id !== "home").map((r) => (
            <tr key={r.id}>
              <th scope="row">
                <a href={href(r.id)}>{r.title}</a>
              </th>
              <td>{r.summary}</td>
              <td>{r.ready ? "可用" : <span className="pl-app-tag">开发中</span>}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </>
  );
}

function checkSummary(check: Check): string {
  if (check.state === "not_checked") return "尚未校验";
  if (check.errorCount > 0) return `有 ${count(check.errorCount)} 处错误`;
  return check.catalogMatches ? "没有发现错误" : "未完整校验";
}
