import { useState } from "react";
import type { WorkspaceState } from "../useWorkspace";
import { NoticeView } from "./NoticeView";

/** 沙盘用的是哪份岛、有什么问题，以及导入和清空自己的扫描数据。 */
export function IslandBar({ files }: { files: WorkspaceState }) {
  const { island, busy, notices, addIslandScan, clearIsland } = files;
  const [asking, setAsking] = useState(false);
  if (!island) return null;
  const { land, preset, mine, problem, added } = island;
  const notice = notices.island;
  const fallback = mine ? "现在只显示你自己的扫描数据" : "现在显示的是示意小岛，不是真实地形";
  const waiting = busy !== null;
  return (
    <div className="pl-app-land">
      <div className="pl-app-land-row">
        <span>
          沙盘地形：
          {!land ? "示意小岛" : !mine ? "默认岛" : preset.state === "ready" ? "默认岛，加上你的扫描数据" : "你的扫描数据"}
        </span>
        <button
          type="button"
          className="pl-app-button pl-app-secondary"
          disabled={waiting}
          onClick={() => {
            setAsking(false);
            void addIslandScan();
          }}
        >
          {busy === "island" ? "正在处理…" : "导入扫描结果"}
        </button>
        {(mine || problem) && !asking && (
          <button
            type="button"
            className="pl-app-button pl-app-secondary"
            disabled={waiting}
            onClick={() => setAsking(true)}
          >
            清空扫描数据
          </button>
        )}
        {asking && (
          <>
            <span>清空后只剩{preset.state === "ready" ? "默认岛" : "示意小岛"}，蓝图不受影响。</span>
            <button
              type="button"
              className="pl-app-button"
              autoFocus
              disabled={waiting}
              onClick={() => {
                setAsking(false);
                void clearIsland();
              }}
            >
              确定清空
            </button>
            <button type="button" className="pl-app-button pl-app-secondary" onClick={() => setAsking(false)}>
              返回
            </button>
          </>
        )}
      </div>
      <div role="status">
        {preset.state === "blank" && (
          <p className="pl-app-hint">这个版本还没有带上默认岛的数据，{fallback}。</p>
        )}
        {preset.state === "missing" && (
          <p>
            <strong>软件里缺少默认岛文件</strong>，{fallback}。重新安装 PokoLoom 可以补上。
          </p>
        )}
        {preset.state === "broken" && (
          <div>
            <p>
              <strong>默认岛文件已损坏</strong>，{fallback}。重新安装 PokoLoom 可以修复。
            </p>
            <details>
              <summary>技术信息</summary>
              <code>{preset.detail}</code>
            </details>
          </div>
        )}
        {problem && <NoticeView notice={problem} what="没有用上你自己的扫描数据" />}
        {notice && notice.type !== "cancelled" && (
          <NoticeView notice={notice} what={notice.type === "failed" ? "你的扫描数据没有改动" : "操作没有完成"} />
        )}
        {!notice && added && (
          <p className="pl-app-hint">
            已并入扫描结果：新看清 {added.filled} 格，再次确认 {added.confirmed} 格，前后矛盾 {added.conflicts} 格
            {added.keptCorrections > 0 && `；${added.keptCorrections} 格与你改正过的不符，保留了你改的`}。
          </p>
        )}
      </div>
    </div>
  );
}
