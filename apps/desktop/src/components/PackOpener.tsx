import type { ReactNode } from "react";
import type { WorkspaceState } from "../useWorkspace";
import { NoticeView } from "./NoticeView";

interface Props {
  files: WorkspaceState;
  /** 当前素材包的说明。 */
  children?: ReactNode;
}

/** 选择或停用素材包，以及最近一次操作的结果。 */
export function PackOpener({ files, children }: Props) {
  const { available, busy, notices, assetPack, packRemembered, chooseAssetPack, dropAssetPack } = files;
  const notice = notices.pack;
  const kept = assetPack && "仍使用原来的素材包。";
  return (
    <div className="pl-app-opener">
      <div className="pl-app-actions">
        <button
          type="button"
          className="pl-app-button pl-app-secondary"
          disabled={!available || busy !== null}
          onClick={() => void chooseAssetPack()}
        >
          {busy === "pack" ? "正在打开…" : assetPack ? "换一个素材包" : "选择素材包文件夹"}
        </button>
        {(assetPack || packRemembered) && (
          <button
            type="button"
            className="pl-app-button pl-app-secondary"
            disabled={busy !== null}
            onClick={() => void dropAssetPack()}
          >
            {assetPack ? "停用素材包" : "不再使用上次的素材包"}
          </button>
        )}
      </div>
      {children}
      <div role="status">
        {notice?.type === "cancelled" && <p className="pl-app-hint">没有选择文件夹。{kept}</p>}
        {notice && notice.type !== "cancelled" && (
          <NoticeView notice={notice} what="素材包没有打开">
            {kept}
          </NoticeView>
        )}
      </div>
    </div>
  );
}
