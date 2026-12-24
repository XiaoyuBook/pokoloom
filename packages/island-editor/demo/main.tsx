import { StrictMode, useMemo, useState } from "react";
import { createRoot } from "react-dom/client";
import catalogJson from "../../../tools/catalog/samples/catalog.sample.json";
import { type CatalogJson, IslandEditor, readCatalog } from "../src";
import { SCENES, type SceneName, brokenPack, buildScene, samplePack } from "./scenes";

const catalog = readCatalog(catalogJson as unknown as CatalogJson);
const PACKS = { none: null, sample: samplePack, broken: brokenPack };
type PackName = keyof typeof PACKS;

const query = new URLSearchParams(location.search);
const initial = <T extends string>(key: string, options: object, fallback: T): T => {
  const value = query.get(key);
  return value !== null && Object.hasOwn(options, value) ? (value as T) : fallback;
};

function Demo() {
  const [scene, setScene] = useState<SceneName>(initial("scene", SCENES, "village"));
  const [pack, setPack] = useState<PackName>(initial("pack", PACKS, "none"));
  const [light, setLight] = useState(query.get("theme") === "light");
  const session = useMemo(() => buildScene(scene, catalog), [scene]);
  document.documentElement.dataset.theme = light ? "light" : "dark";
  Object.assign(window, { session });
  return (
    <>
      <div className="demo-bar">
        <span>岛屿编辑器演示</span>
        <label>
          场景{" "}
          <select value={scene} onChange={(e) => setScene(e.target.value as SceneName)}>
            {Object.entries(SCENES).map(([value, label]) => (
              <option key={value} value={value}>
                {label}
              </option>
            ))}
          </select>
        </label>
        <label>
          素材包{" "}
          <select value={pack} onChange={(e) => setPack(e.target.value as PackName)}>
            <option value="none">默认外观</option>
            <option value="sample">原创示例</option>
            <option value="broken">有缺失和损坏</option>
          </select>
        </label>
        <label>
          <input type="checkbox" checked={light} onChange={(e) => setLight(e.target.checked)} />{" "}
          浅色
        </label>
      </div>
      <div className="demo-editor">
        <IslandEditor session={session} assetPack={PACKS[pack]} />
      </div>
    </>
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Demo />
  </StrictMode>,
);
