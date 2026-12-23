import type { ReactNode } from "react";
import { issueMessage } from "../messages";
import type { Notice } from "../useWorkspace";

const CRASHED = { title: "桌面后端没有响应", fix: "再试一次。仍然失败时，重新启动 PokoLoom。" };

export const noticeMessage = (notice: Exclude<Notice, { type: "cancelled" }>) =>
  notice.type === "failed" ? issueMessage(notice.failure.code) : CRASHED;

interface Props {
  notice: Exclude<Notice, { type: "cancelled" }>;
  /** 没有完成的操作，如「没有打开蓝图」。 */
  what: string;
  children?: ReactNode;
}

/** 操作失败的原因、处理办法和技术信息。 */
export function NoticeView({ notice, what, children }: Props) {
  const { title, fix } = noticeMessage(notice);
  const file = notice.type === "failed" ? notice.failure.fileName : "";
  return (
    <div className="pl-app-problem">
      <p>
        <strong>{title}</strong>
      </p>
      <p>
        {what}
        {file && (
          <>
            {" "}
            <span className="pl-app-file">{file}</span>
          </>
        )}
        。{fix}
        {children}
      </p>
      <details>
        <summary>技术信息</summary>
        <code>
          {notice.type === "failed" ? `${notice.failure.code}：${notice.failure.detail}` : notice.detail}
        </code>
      </details>
    </div>
  );
}
