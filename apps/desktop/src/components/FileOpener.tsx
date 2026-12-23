import type { FileKind } from "../api";
import { issueMessage } from "../messages";
import type { Notice, WorkspaceState } from "../useWorkspace";

const NAMES: Record<FileKind, string> = { catalog: "素材目录", blueprint: "蓝图" };

/** 打开按钮，以及最近一次打开的结果。 */
export function FileOpener({ kind, files }: { kind: FileKind; files: WorkspaceState }) {
  const { available, busy, notices, open } = files;
  const current = files.workspace[kind]?.fileName;
  const notice = notices[kind];
  return (
    <div className="pl-app-opener">
      <button
        type="button"
        className="pl-app-button"
        disabled={!available || busy !== null}
        onClick={() => open(kind)}
      >
        {busy === kind ? "正在打开…" : current ? `换一份${NAMES[kind]}` : `打开${NAMES[kind]}`}
      </button>
      {!available && <p className="pl-app-hint">浏览器里只能看界面，打开文件需要桌面软件。</p>}
      <div role="status">{notice && <NoticeView kind={kind} notice={notice} current={current} />}</div>
    </div>
  );
}

interface NoticeProps {
  kind: FileKind;
  notice: Notice;
  current: string | undefined;
}

function NoticeView({ kind, notice, current }: NoticeProps) {
  const kept = current && (
    <>
      仍显示 <span className="pl-app-file">{current}</span>。
    </>
  );
  if (notice.type === "cancelled") {
    return <p className="pl-app-hint">没有选择文件{kept ? <>，{kept}</> : "。"}</p>;
  }
  const failed = notice.type === "failed";
  const message = failed
    ? issueMessage(notice.failure.code)
    : { title: "桌面后端没有响应", fix: "再试一次。仍然失败时，重新启动 PokoLoom。" };
  return (
    <div className="pl-app-problem">
      <p>
        <strong>{message.title}</strong>
      </p>
      <p>
        {failed && (
          <>
            没有打开{NAMES[kind]} <span className="pl-app-file">{notice.failure.fileName}</span>。
          </>
        )}
        {message.fix}
        {kept}
      </p>
      <details>
        <summary>技术信息</summary>
        <code>{failed ? `${notice.failure.code}：${notice.failure.detail}` : notice.detail}</code>
      </details>
    </div>
  );
}
