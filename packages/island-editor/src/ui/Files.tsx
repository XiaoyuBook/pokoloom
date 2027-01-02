import { useState } from "react";
import { type EditorSession, type AssetPackSource, messageOf, readPack } from "../core";
import { Icon, type IconName } from "../paper";
import type { EditorHost } from "./host";
import { NewPlanForm } from "./NewPlanForm";

export function markExportedIfCurrent(session: EditorSession, revision: number, saved: boolean): void {
  if (saved && session.state.revision === revision) session.markExported();
}

/** 左下角的文件操作。宿主有自己的入口时不显示。 */
export function Files({
  session,
  host,
  onPack,
}: {
  session: EditorSession;
  host: EditorHost;
  onPack: (pack: AssetPackSource) => void;
}) {
  const [asking, setAsking] = useState(false);
  const run = async (label: string, action: () => Promise<unknown>) => {
    try {
      await action();
    } catch (cause) {
      session.notify("error", `${label}失败：${messageOf(cause)}`);
    }
  };
  const open = () =>
    run("打开", async () => {
      const text = await host.openBlueprint();
      if (text !== null) session.importBlueprint(text);
    });
  const save = () =>
    run("保存", async () => {
      const revision = session.state.revision;
      const source = session.exportBlueprint();
      markExportedIfCurrent(session, revision, await host.saveBlueprint(source));
    });
  const choosePack = () =>
    run("选择素材包", async () => {
      const next = await host.openAssetPack();
      if (!next) return;
      // 清单不能用时，原来的素材包继续使用。
      await readPack(next);
      onPack(next);
    });
  const actions: [string, IconName, string, () => void][] = [
    ["新建", "blocks", "新建规划", () => setAsking(!asking)],
    ["打开", "file", "打开蓝图", () => void open()],
    ["保存", "fold", "保存蓝图", () => void save()],
    ["素材包", "pack", "选择素材包文件夹（实验功能）", () => void choosePack()],
  ];
  return (
    <div className="pl-files">
      {asking && (
        <div
          className="pl-letter"
          onKeyDown={(e) => {
            if (e.key !== "Escape") return;
            e.stopPropagation();
            setAsking(false);
          }}
        >
          <div className="pl-fold">
            <NewPlanForm
              session={session}
              land={host.land}
              onCancel={() => setAsking(false)}
              onCreate={(plan) => {
                session.replace(plan);
                if (host.land && plan.terrain === host.land.terrain) {
                  session.setSite(host.land.site);
                  session.setLand(host.land);
                }
                setAsking(false);
              }}
            >
              当前规划会被替换，可用撤销找回。
            </NewPlanForm>
          </div>
        </div>
      )}
      <div className="pl-files-row" role="group" aria-label="文件">
        {actions.map(([label, icon, title, act]) => (
          <button key={label} type="button" className="pl-stamp pl-flat" title={title} onClick={act}>
            <span className="pl-face">
              <Icon name={icon} />
              {label}
            </span>
          </button>
        ))}
      </div>
    </div>
  );
}
