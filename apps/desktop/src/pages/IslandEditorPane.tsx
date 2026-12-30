import { IslandEditor } from "@pokoloom/island-editor";
import type { EditorHost, EditorSession } from "@pokoloom/island-editor";
import "@pokoloom/island-editor/style.css";
import { useMemo } from "react";
import { beginModalRest, endModalRest } from "../api";
import { noticeMessage } from "../components/NoticeView";
import { issueMessage } from "../messages";
import type { Notice, WorkspaceState } from "../useWorkspace";

/** 编辑器会把抛出的说明显示在画面下方。 */
function check(notice: Notice | undefined): void {
  if (!notice || notice.type === "cancelled") return;
  const { title, fix } = noticeMessage(notice);
  throw new Error(`${title}。${fix}`);
}

/** 单独成块按需载入，Three.js 只在打开沙盘页时下载。 */
export default function IslandEditorPane({ files, session }: { files: WorkspaceState; session: EditorSession }) {
  const { open, save, newPlan, chooseAssetPack } = files;
  const land = files.island?.land ?? undefined;
  const host = useMemo<EditorHost>(
    () => ({
      // 打开后整个会话都会更换，所以不把内容交回编辑器。
      async openBlueprint() {
        check(await open("blueprint"));
        return null;
      },
      async saveBlueprint(json) {
        const notice = await save({ text: json, revision: session.state.revision });
        check(notice);
        return !notice;
      },
      async openAssetPack() {
        check(await chooseAssetPack());
        return null;
      },
      async beforeModal() {
        try {
          const hold = await beginModalRest();
          if (hold === null) return;
          return () => {
            void endModalRest(hold).catch(() => {});
          };
        } catch (code) {
          const { title, fix } = issueMessage(String(code));
          throw new Error(`${title}。${fix}`);
        }
      },
      land,
      async newPlan(plan) {
        check(await newPlan(plan));
      },
    }),
    [open, save, newPlan, chooseAssetPack, session, land],
  );
  return <IslandEditor session={session} host={host} assetPack={files.assetPack} />;
}
