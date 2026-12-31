import { StrictMode, useMemo, useState } from "react";
import { createRoot } from "react-dom/client";
import catalogJson from "../../../tools/catalog/samples/catalog.sample.json";
import { type CatalogJson, IslandEditor, readCatalog } from "../src";
import "../src/style.css";
import { loadLocal } from "./local";
import { SCENES, type SceneName, brokenPack, buildScene, samplePack } from "./scenes";

const sample = readCatalog(catalogJson as unknown as CatalogJson);
const query = new URLSearchParams(location.search);
const local = await loadLocal(query.get("island"));
const PACKS = {
  ...(local && { local: { label: "本机图标", source: local.pack } }),
  none: { label: "默认外观", source: null },
  sample: { label: "原创示例", source: samplePack },
  broken: { label: "有缺失和损坏", source: brokenPack },
};

// 村庄要用完整目录里的物件才搭得出来。
const { hamlet: _, local: __, ...platforms } = SCENES;
const { local: ___, ...bundled } = SCENES;
const scenes = local?.preset ? SCENES : local ? bundled : platforms;

const initial = <T extends string>(key: string, options: object, fallback: T): T => {
  const value = query.get(key);
  return value !== null && Object.hasOwn(options, value) ? (value as T) : fallback;
};

function Demo() {
  const [scene, setScene] = useState<SceneName>(initial("scene", scenes, "island"));
  const [pack, setPack] = useState(initial("pack", PACKS, Object.keys(PACKS)[0]!));
  const [night, setNight] = useState(query.get("theme") === "dark");
  // 平台上的几个场景用的是样本目录里的物件。
  const catalog = ["island", "hamlet", "local"].includes(scene) && local ? local.catalog : sample;
  const session = useMemo(() => buildScene(scene, catalog, local), [scene, catalog]);
  document.documentElement.dataset.theme = night ? "dark" : "light";
  Object.assign(window, { session });
  return (
    <>
      <div className="demo-bar">
        <span>岛屿编辑器演示</span>
        <label>
          场景{" "}
          <select value={scene} onChange={(e) => setScene(e.target.value as SceneName)}>
            {Object.entries(scenes).map(([value, label]) => (
              <option key={value} value={value}>
                {label}
              </option>
            ))}
          </select>
        </label>
        {scene === "local" && local && local.islands.length > 0 && (
          <label>
            岛{" "}
            <select
              value={local.island ?? ""}
              onChange={(e) => {
                // 一座岛有几兆，换岛就重新打开页面。
                location.search = `${new URLSearchParams({ scene, pack, island: e.target.value })}`;
              }}
            >
              <option value="">默认岛＋我的数据</option>
              {local.islands.map(({ id, name }) => (
                <option key={id} value={id}>
                  {name}
                </option>
              ))}
            </select>
          </label>
        )}
        <label>
          外观{" "}
          <select value={pack} onChange={(e) => setPack(e.target.value)}>
            {Object.entries(PACKS).map(([value, { label }]) => (
              <option key={value} value={value}>
                {label}
              </option>
            ))}
          </select>
        </label>
        <label>
          <input type="checkbox" checked={night} onChange={(e) => setNight(e.target.checked)} />{" "}
          夜晚
        </label>
      </div>
      <div className="demo-editor">
        <IslandEditor
          session={session}
          assetPack={PACKS[pack as keyof typeof PACKS]!.source}
          title={query.get("title") ?? undefined}
          night={night}
          scale={Number(query.get("scale") ?? 1)}
        />
      </div>
    </>
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Demo />
  </StrictMode>,
);
