import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import react from "@vitejs/plugin-react";
import type { Plugin } from "vite";
import { defineConfig } from "vitest/config";

/**
 * 本机试用另一份默认岛：把 POKOLOOM_DEFAULT_ISLAND 设为文件路径，代替 `data/default-island.json`。
 * 设了这个变量再构建，产物里就带着那份文件，不要拿去发布。
 */
function localIsland(file = process.env.POKOLOOM_DEFAULT_ISLAND): Plugin {
  const shipped = resolve(import.meta.dirname, "../../data/default-island.json").replaceAll("\\", "/");
  return {
    name: "pokoloom-local-island",
    enforce: "pre",
    load(id) {
      if (!file || id.replaceAll("\\", "/") !== `${shipped}?raw`) return null;
      this.addWatchFile(file);
      this.warn(`默认岛改用本机文件 ${file}，构建产物不要发布`);
      return `export default ${JSON.stringify(readFileSync(file, "utf8"))}`;
    },
  };
}

export default defineConfig({
  plugins: [react(), localIsland()],
  // 组件包以链接方式安装，自带的开发依赖不能混进来。
  resolve: { dedupe: ["react", "react-dom", "three"] },
  // 端口须与 src-tauri/tauri.conf.json 的 devUrl 一致。
  server: { port: 5183, strictPort: true, watch: { ignored: ["**/src-tauri/**"] } },
  build: {
    // 主窗口和悬浮窗各有一个页面。
    rolldownOptions: { input: ["index.html", "pad.html"] },
    // 三维编辑器单独成块，从本机磁盘按页载入，不必再拆。
    chunkSizeWarningLimit: 1000,
  },
  // 有的测试要从头到尾走一遍界面，机器忙的时候会超过默认的 5 秒。
  test: { environment: "jsdom", include: ["src/**/*.test.{ts,tsx}"], restoreMocks: true, testTimeout: 30_000 },
});
