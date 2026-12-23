import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

export default defineConfig({
  plugins: [react()],
  // 组件包以链接方式安装，自带的开发依赖不能混进来。
  resolve: { dedupe: ["react", "react-dom", "three"] },
  // 端口须与 src-tauri/tauri.conf.json 的 devUrl 一致。
  server: { port: 5183, strictPort: true, watch: { ignored: ["**/src-tauri/**"] } },
  // 三维编辑器单独成块，从本机磁盘按页载入，不必再拆。
  build: { chunkSizeWarningLimit: 800 },
  test: { environment: "jsdom", include: ["src/**/*.test.{ts,tsx}"], restoreMocks: true },
});
