import { useEffect } from "react";
import { useEscape } from "../desk/useEscape";
import type { UnsavedQuestion } from "../useWorkspace";
import { NoticeView } from "./NoticeView";

/**
 * 新建、打开或换目录之前，询问怎么处理岛上没保存的改动。
 * 不用浏览器的模态对话框：那会连同急停一起禁用。其余部分由 `App` 设为不可操作。
 */
export function UnsavedDialog({ question }: { question: UnsavedQuestion }) {
  const { problem, from, answer } = question;
  useEffect(
    () => () => {
      if (from instanceof HTMLElement) from.focus({ preventScroll: true });
    },
    [from],
  );
  useEscape(true, () => answer("cancel"));
  return (
    <div className="pl-app-overlay">
      <div role="dialog" className="pl-app-ask pl-letter" aria-labelledby="pl-app-unsaved">
        <div className="pl-fold" data-tone="blue">
          <h2 id="pl-app-unsaved">岛上有没保存的改动</h2>
        </div>
        <div className="pl-fold">
          <p>继续之前，要先保存吗？不保存的话，这些改动会丢失。</p>
          <NoticeView notice={problem} what="没有保存" />
          <div className="pl-app-actions">
            <button type="button" className="pl-button pl-primary" autoFocus onClick={() => answer("save")}>
              保存
            </button>
            <button type="button" className="pl-button" onClick={() => answer("discard")}>
              不保存
            </button>
            <button type="button" className="pl-button" onClick={() => answer("cancel")}>
              返回
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
