import type { ReactNode } from "react";
import { issueMessage } from "../messages";
import type { Notice } from "../useWorkspace";

const CRASHED = { title: "桌面后端没有响应", fix: "再试一次。仍然失败时，重新启动 PokoLoom。" };

export const noticeMessage = (notice: Exclude<Notice, { type: "cancelled" }>) => {
  if (notice.type === "failed") return issueMessage(notice.failure.code);
  if (notice.type === "unusable") {
    return { title: notice.reason, fix: "选择直接包含 pack.json 的那一层文件夹，或换一个素材包。" };
  }
  return CRASHED;
};

interface Props {
  /** 已经完成或用户自己取消的，什么都不写。 */
  notice: Notice | null | undefined;
  /** 没有完成的操作，如「没有打开蓝图」。 */
  what: string;
  children?: ReactNode;
}

/** 操作失败的原因、处理办法和技术信息。 */
export function NoticeView({ notice, what, children }: Props) {
  if (!notice || notice.type === "cancelled") return null;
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
      {notice.type !== "unusable" && (
        <details>
          <summary>技术信息</summary>
          <code>
            {notice.type === "failed" ? `${notice.failure.code}：${notice.failure.detail}` : notice.detail}
          </code>
        </details>
      )}
    </div>
  );
}
