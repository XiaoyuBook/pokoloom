import type { EditorSession } from "../core";
import type { AssetPack } from "../render/packLoader";
import { useSession } from "./useSession";

/** 素材包里用不了的东西。逐项列出来，直到用户说知道了。 */
export function PackReport({
  pack,
  session,
  onClose,
}: {
  pack: AssetPack;
  session: EditorSession;
  onClose: () => void;
}) {
  const catalog = useSession(session, (s) => s.plan.catalog);
  if (pack.issues.length === 0) return null;
  const names = new Map([...catalog.placeables.values()].map((p) => [p.assetKey, p.name]));
  return (
    <div className="pl-letter pl-pack-report">
      <details className="pl-fold" open>
        <summary>
          素材包「{pack.name}」有 {pack.issues.length} 项不可用，已改用默认外观
        </summary>
        <ul>
          {pack.issues.map((issue, i) => (
            <li key={i}>
              <b>{names.get(issue.assetKey) ?? issue.assetKey}</b> {issue.message}
            </li>
          ))}
        </ul>
        <button type="button" className="pl-button" onClick={onClose}>
          知道了
        </button>
      </details>
    </div>
  );
}
