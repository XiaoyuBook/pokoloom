import type { EditorSession } from "@pokoloom/island-editor/core";
import { useIconPack } from "@pokoloom/island-editor/icons";
import type { IconPack } from "@pokoloom/island-editor/icons";
import { Numeral } from "@pokoloom/island-editor/paper";
import { Suspense, lazy, useState } from "react";
import { FileOpener } from "../components/FileOpener";
import { NoticeView } from "../components/NoticeView";
import { PackOpener } from "../components/PackOpener";
import { checkSummary } from "../desk/Desk";
import { Fold, Letter } from "../desk/Letter";
import type { PaperId } from "../desk/papers";
import { count } from "../format";
import { usePieces } from "../stage/Island";
import type { WorkspaceState } from "../useWorkspace";
import { LandFold } from "./LandFold";

// 和岛在同一块里，用到时多半已经载入。
const NewPlanForm = lazy(() => import("@pokoloom/island-editor").then((all) => ({ default: all.NewPlanForm })));

interface Props {
  files: WorkspaceState;
  title: string;
  onOpen: (paper: PaperId) => void;
  onClose: () => void;
}

/** 这座岛的规划：保存、打开和新建，校验结果，以及它用的素材。 */
export function PlanLetter({ files, title, onOpen, onClose }: Props) {
  const { session, blocked, busy, unsaved, workspace, available, notices } = files;
  const { catalog, blueprint } = workspace;
  /** 点「新建」时岛上的那一份。它换成了别的，表单就收起来，不会过一会儿又自己出来。 */
  const [asked, setAsked] = useState<EditorSession | null>(null);
  const creating = session !== null && asked === session;
  const pieces = usePieces(session);
  const idle = !available || busy !== null;
  return (
    <Letter
      from="plan"
      title={catalog || blueprint ? title : "蓝图和素材目录"}
      onClose={onClose}
      cover={
        session && (
          <div className="pl-app-letter-line">
            <p role="status">
              {busy === "save"
                ? "正在保存…"
                : unsaved
                  ? "有未保存的改动"
                  : blueprint
                    ? "已保存"
                    : "还没有保存成文件"}
            </p>
            <p className="pl-app-ticket-value">
              <Numeral size={30}>{pieces}</Numeral>
              <i>件</i>
            </p>
          </div>
        )
      }
    >
      {!catalog && <CatalogFold files={files} onOpen={onOpen} />}
      <Fold title={creating ? "新建规划" : catalog ? undefined : "蓝图"}>
        {creating ? (
          <Suspense>
            <NewPlanForm
              session={session}
              land={files.island?.land ?? undefined}
              onCreate={(plan) => void files.newPlan(plan)}
              onCancel={() => setAsked(null)}
            >
              现在这份会关掉。有没保存的改动时，会先问你。
            </NewPlanForm>
          </Suspense>
        ) : (
          <>
            {blueprint && blocked && (
              <Problem title="这份蓝图不能在岛上编辑" name={blueprint.fileName} reason={blocked}>
                仍可查看内容和校验结果。要继续编辑，请换用匹配的素材目录、换一份蓝图，或新建规划。
              </Problem>
            )}
            <div className="pl-app-actions">
              {session && (
                <button type="button" className="pl-button pl-primary" disabled={idle} onClick={() => void files.save()}>
                  {busy === "save" ? "正在保存…" : "保存"}
                </button>
              )}
              {catalog && (
                <button
                  type="button"
                  className="pl-button"
                  disabled={idle}
                  onClick={() => (session ? setAsked(session) : void files.newPlan())}
                >
                  新建
                </button>
              )}
              <FileOpener kind="blueprint" files={files} />
            </div>
          </>
        )}
        {/* 填着新规划时，票签上照样能保存和打开，没有成功也要看得到原因。 */}
        <div role="status">
          {creating && <NoticeView notice={notices.blueprint} what="没有打开蓝图" />}
          <NoticeView notice={notices.save} what="没有保存" />
          <NoticeView notice={notices.new} what="没有新建" />
        </div>
      </Fold>
      {session && !blueprint && (
        <Fold title="校验">
          <p className="pl-app-hint">保存成文件后，这里会有校验结果、平面图和材料数量。</p>
        </Fold>
      )}
      {blueprint && (
        <Fold title="校验">
          <p>
            <strong>{checkSummary(blueprint.check)}</strong>
            {unsaved && "。这是文件里的内容，保存后会更新。"}
          </p>
          <button type="button" className="pl-link" onClick={() => onOpen("drawing")}>
            平面图、材料和明细
          </button>
        </Fold>
      )}
      {catalog && <CatalogFold files={files} onOpen={onOpen} />}
      <LandFold files={files} />
      <Fold title="素材包">
        <Pack files={files} />
      </Fold>
      <Fold>
        <Later />
      </Fold>
    </Letter>
  );
}

/** 还没有素材目录时排在最前面：没有它，别的都做不了。 */
function CatalogFold({ files, onOpen }: { files: WorkspaceState; onOpen: (paper: PaperId) => void }) {
  const { catalog, blueprint } = files.workspace;
  return (
    <Fold title="素材目录">
      {catalog && !blueprint && files.blocked && (
        <Problem title="这份素材目录不能用来规划" name={catalog.fileName} reason={files.blocked}>
          请换一份素材目录。
        </Problem>
      )}
      {catalog ? (
        <p>
          <span className="pl-app-file">{catalog.fileName}</span>，{count(catalog.entries.length)} 个条目。
          <button type="button" className="pl-link" onClick={() => onOpen("catalog")}>
            查找条目
          </button>
        </p>
      ) : (
        <p>先打开素材目录，才知道有哪些物件、各占几格。打开后可以新建规划，或编辑已有的蓝图。</p>
      )}
      <FileOpener kind="catalog" files={files} />
      <NoticeView notice={files.restoreFailed} what="没有恢复上次打开的内容" />
    </Fold>
  );
}

/** 文件打开了，但不能用来编辑：是哪一份、为什么、接下来怎么办。 */
function Problem({ title, name, reason, children }: { title: string; name: string; reason: string; children: string }) {
  return (
    <div className="pl-app-problem">
      <p>
        <strong>{title}</strong>
      </p>
      <p>
        <span className="pl-app-file">{name}</span>：{reason}
      </p>
      <p>{children}</p>
    </div>
  );
}

function Pack({ files }: { files: WorkspaceState }) {
  const pack = useIconPack(files.assetPack);
  return (
    <PackOpener files={files}>
      <PackStatus pack={pack} />
    </PackOpener>
  );
}

function PackStatus({ pack }: { pack: IconPack }) {
  if (pack.status === "none") {
    return <p className="pl-app-hint">实验功能：换上自己的图标、贴图或模型，只在本机读取。不选也能使用全部功能。</p>;
  }
  if (pack.status === "loading") return <p className="pl-app-hint">正在读取素材包…</p>;
  if (pack.status === "failed") return <p>素材包没有载入：{pack.message}。</p>;
  return (
    <p>
      素材包「<span className="pl-app-file">{pack.name}</span>」
      {pack.icons ? "提供图标。" : "提供贴图和模型，在岛上显示。"}
    </p>
  );
}

const PLANS = [
  {
    title: "自动建造",
    plans: [
      "选一份校验通过的蓝图，确认材料和位置后开始施工",
      "每放一格都用采集画面核对，结果写回岛上",
      "画面中断、设备断开或目标不明时自动停下，确认安全后再继续",
      "首个版本只摆放方块，不会拆除已有的方块",
    ],
  },
  {
    title: "背包盘点",
    plans: ["记录背包和仓库里的材料数量", "对照蓝图，列出还缺哪些材料", "查看哪些家具图纸还没有获得"],
  },
];

/** 还没做完的功能：标明开发中，点开看以后能做什么。 */
function Later() {
  return PLANS.map(({ title, plans }) => (
    <details key={title}>
      <summary>
        {title} <span className="pl-chop" data-todo="">开发中</span>
      </summary>
      <ul className="pl-app-list">
        {plans.map((plan) => (
          <li key={plan}>{plan}</li>
        ))}
      </ul>
    </details>
  ));
}
