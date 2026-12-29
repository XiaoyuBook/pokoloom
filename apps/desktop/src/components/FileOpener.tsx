import type { FileKind } from "../api";
import type { WorkspaceState } from "../useWorkspace";
import { NoticeView } from "./NoticeView";

const NAMES: Record<FileKind, string> = { catalog: "素材目录", blueprint: "蓝图" };

/** 打开按钮，以及最近一次打开的结果。 */
export function FileOpener({ kind, files }: { kind: FileKind; files: WorkspaceState }) {
  const { available, busy, notices, open, restoring } = files;
  const name = NAMES[kind];
  const current = files.workspace[kind]?.fileName;
  const notice = notices[kind];
  const kept = current && (
    <>
      仍显示 <span className="pl-app-file">{current}</span>。
    </>
  );
  return (
    <div className="pl-app-opener">
      <button
        type="button"
        className={kind === "catalog" && !current ? "pl-button pl-primary" : "pl-button"}
        disabled={!available || busy !== null}
        onClick={() => void open(kind)}
      >
        {busy === kind ? "正在打开…" : busy === "save" ? "正在保存…" : current ? `换一份${name}` : `打开${name}`}
      </button>
      {/* 两个打开按钮总在一起，说一次就够。 */}
      {!available && kind === "catalog" && (
        <p className="pl-app-hint">浏览器里只能看界面，打开文件需要桌面软件。</p>
      )}
      <div role="status">
        {kind === "catalog" && restoring && !current && (
          <p className="pl-app-hint">正在打开上次的素材目录…也可以现在另选一份。</p>
        )}
        {notice?.type === "cancelled" && (
          <p className="pl-app-hint">没有选择文件{kept ? <>，{kept}</> : "。"}</p>
        )}
        {notice && notice.type !== "cancelled" && (
          <NoticeView notice={notice} what={`没有打开${name}`}>
            {kept}
          </NoticeView>
        )}
      </div>
    </div>
  );
}
