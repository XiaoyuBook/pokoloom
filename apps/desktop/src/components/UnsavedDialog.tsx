import { useEffect, useState } from "react";
import type { UnsavedQuestion } from "../useWorkspace";
import { NoticeView } from "./NoticeView";

/**
 * 新建、打开或换目录之前，询问怎么处理沙盘里没保存的改动。
 * 不用浏览器的模态对话框：那会连同顶栏一起禁用，急停就按不到了。
 * 导航和页面由 `App` 设为不可操作。
 */
export function UnsavedDialog({ question }: { question: UnsavedQuestion }) {
  const { problem, answer } = question;
  const [previous] = useState(() => document.activeElement);
  useEffect(
    () => () => {
      if (previous instanceof HTMLElement) previous.focus();
    },
    [previous],
  );
  return (
    <div className="pl-app-overlay">
      <div
        role="dialog"
        className="pl-app-dialog"
        aria-labelledby="pl-app-unsaved"
        onKeyDown={(event) => {
          if (event.key === "Escape") answer("cancel");
        }}
      >
        <h2 id="pl-app-unsaved">沙盘里有没保存的改动</h2>
        <p>继续之前，要先保存吗？不保存的话，这些改动会丢失。</p>
        {problem && problem.type !== "cancelled" && <NoticeView notice={problem} what="没有保存" />}
        <div className="pl-app-answers">
          <button type="button" className="pl-app-button" autoFocus onClick={() => answer("save")}>
            保存
          </button>
          <button type="button" className="pl-app-button pl-app-secondary" onClick={() => answer("discard")}>
            不保存
          </button>
          <button type="button" className="pl-app-button pl-app-secondary" onClick={() => answer("cancel")}>
            返回
          </button>
        </div>
      </div>
    </div>
  );
}
