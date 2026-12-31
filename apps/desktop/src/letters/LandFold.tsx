import { useState } from "react";
import { NoticeView } from "../components/NoticeView";
import { Fold } from "../desk/Letter";
import type { WorkspaceState } from "../useWorkspace";

/** 地形用的是哪份岛、有什么问题，以及导入和清空自己的扫描数据。 */
export function LandFold({ files }: { files: WorkspaceState }) {
  const { island, available, busy, notices, addIslandScan, clearIsland } = files;
  const [asking, setAsking] = useState(false);
  if (!island) return null;
  const { land, preset, mine, problem, added } = island;
  const notice = notices.island;
  const fallback = mine ? "现在只显示你自己的扫描数据" : "现在显示的是示意小岛，不是真实地形";
  const idle = !available || busy !== null;
  return (
    <Fold title="岛的地形">
      <p>
        {!land ? "示意小岛" : !mine ? "默认岛" : preset.state === "ready" ? "默认岛，加上你的扫描数据" : "你的扫描数据"}
      </p>
      <div className="pl-app-actions">
        <button
          type="button"
          className="pl-button"
          disabled={idle}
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
            className="pl-button"
            disabled={idle}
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
              className="pl-button pl-primary"
              autoFocus
              disabled={idle}
              onClick={() => {
                setAsking(false);
                void clearIsland();
              }}
            >
              确定清空
            </button>
            <button type="button" className="pl-button" onClick={() => setAsking(false)}>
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
        <NoticeView notice={problem} what="没有用上你自己的扫描数据" />
        <NoticeView notice={notice} what={notice?.type === "failed" ? "你的扫描数据没有改动" : "操作没有完成"} />
        {!notice && added && (
          <p className="pl-app-hint">
            已并入扫描结果：新看清 {added.filled} 格，再次确认 {added.confirmed} 格，前后矛盾 {added.conflicts} 格
            {added.keptCorrections > 0 && `；${added.keptCorrections} 格与你改正过的不符，保留了你改的`}。
          </p>
        )}
      </div>
    </Fold>
  );
}
