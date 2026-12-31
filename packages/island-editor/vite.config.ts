import { createReadStream, existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { join, normalize, sep } from "node:path";
import react from "@vitejs/plugin-react";
import type { Plugin } from "vite";
import { defineConfig } from "vitest/config";

/**
 * 开发演示页时可以改用本机的完整目录和图标：把 POKOLOOM_LOCAL_ROOT 设为放有
 * local-assets/ 和 resourcepacks/ 的目录。只在开发服务器上提供，不进入任何构建产物。
 */
function localData(root = process.env.POKOLOOM_LOCAL_ROOT): Plugin {
  const packs = root && join(root, "resourcepacks");
  const pack =
    packs && existsSync(packs)
      ? readdirSync(packs).find((name) => existsSync(join(packs, name, "pack.json")))
      : undefined;
  const islands = root && join(root, "local-assets/islands");
  /** 可以切换的几座岛：文件名（不带后缀）和文件里写的名称。 */
  const listIslands = () =>
    (islands && existsSync(islands) ? readdirSync(islands) : [])
      .filter((file) => file.endsWith(".json"))
      .sort()
      .map((file) => ({
        id: file.slice(0, -".json".length),
        name: (JSON.parse(readFileSync(join(islands!, file), "utf8")) as { name: string }).name,
      }));
  const locate = (url: string): string | null => {
    if (!root) return null;
    if (url === "/catalog.json") return join(root, "local-assets/catalog/catalog.json");
    if (url === "/default-island.json" || url === "/my-island.json") return join(root, "local-assets", url);
    if (islands && /^\/islands\/\w+\.json$/.test(url)) return join(root, "local-assets", url);
    if (!packs || !pack || !url.startsWith("/pack/")) return null;
    const base = join(packs, pack) + sep;
    const path = normalize(join(base, decodeURIComponent(url.slice("/pack/".length))));
    return path.startsWith(base) ? path : null;
  };
  return {
    name: "pokoloom-local-data",
    apply: "serve",
    configureServer(server) {
      server.middlewares.use("/@local", (request, response) => {
        const url = (request.url ?? "").split("?")[0]!;
        if (url === "/islands.json") {
          response.setHeader("Content-Type", "application/json");
          response.end(JSON.stringify(listIslands()));
          return;
        }
        const path = locate(url);
        if (!path || !existsSync(path) || !statSync(path).isFile()) {
          response.statusCode = 404;
          response.end();
          return;
        }
        response.setHeader("Content-Type", path.endsWith(".json") ? "application/json" : "image/png");
        createReadStream(path).pipe(response);
      });
    },
  };
}

export default defineConfig(({ mode }) => ({
  plugins: [react(), localData()],
  // 演示页直接读取仓库里的样本目录和示例蓝图。
  server: { fs: { allow: ["../.."] } },
  build:
    mode === "demo"
      ? { outDir: "dist-demo" }
      : {
          lib: {
            // 产物放在子目录内：若叫 core.js，类型文件里的 "./core" 会错误地指向它。
            entry: {
              index: "src/index.ts",
              "core/index": "src/core/index.ts",
              "icons/index": "src/icons/index.ts",
              "paper/index": "src/paper/index.ts",
            },
            formats: ["es"],
            cssFileName: "style",
          },
          rollupOptions: { external: [/^react($|\/)/, /^react-dom($|\/)/, /^three($|\/)/] },
        },
  // 一个属性测试要试几十个例子，机器忙的时候会超过默认的 5 秒。
  test: { include: ["test/**/*.test.{ts,tsx}"], testTimeout: 30_000 },
}));
