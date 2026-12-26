import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

export default defineConfig(({ mode }) => ({
  plugins: [react()],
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
            },
            formats: ["es"],
            cssFileName: "style",
          },
          rollupOptions: { external: [/^react($|\/)/, /^react-dom($|\/)/, /^three($|\/)/] },
        },
  test: { include: ["test/**/*.test.{ts,tsx}"] },
}));
