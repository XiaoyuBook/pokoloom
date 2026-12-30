// 量演示页转动和缩放时的帧间隔。不随 npm ci 安装 Playwright，本机有才能跑：
//   npm run dev -- --port 5199
//   node scripts/measureFrames.mjs "http://localhost:5199/?scene=wide"
// 没有显卡的机器上浏览器用软件渲染，数字只能互相比较，不能代表有显卡时的帧率。
import { createRequire } from "node:module";

// 全局安装的 Playwright 只有 require 找得到。
const { chromium } = createRequire(import.meta.url)("playwright");

const url = process.argv[2];
if (!url) throw new Error("用法：node scripts/measureFrames.mjs <演示页地址>");
const browser = await chromium.launch({
  args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"],
});
const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 1 });
await page.addInitScript(() => {
  // 数每一帧交给显卡的三角形。
  const get = HTMLCanvasElement.prototype.getContext;
  HTMLCanvasElement.prototype.getContext = function (kind, ...rest) {
    const gl = get.call(this, kind, ...rest);
    if (gl && kind.startsWith("webgl") && !gl.__counted) {
      gl.__counted = true;
      window.__gl = gl;
      window.__triangles = 0;
      for (const name of ["drawElements", "drawElementsInstanced", "drawArrays", "drawArraysInstanced"]) {
        const draw = gl[name].bind(gl);
        gl[name] = (...a) => {
          const count = name.startsWith("drawElements") ? a[1] : a[2];
          window.__triangles += (count / 3) * (name.endsWith("Instanced") ? a.at(-1) : 1);
          return draw(...a);
        };
      }
    }
    return gl;
  };
});
await page.goto(url);
await page.waitForSelector("canvas", { timeout: 120_000 });
await page.waitForTimeout(8000);
const renderer = await page.evaluate(() => {
  const info = window.__gl.getExtension("WEBGL_debug_renderer_info");
  return info ? window.__gl.getParameter(info.UNMASKED_RENDERER_WEBGL) : "不知道";
});
console.log("渲染器：", renderer);

async function measure(label, act) {
  await page.evaluate(() => {
    window.__frames = [];
    window.__triangles = 0;
    const tick = (t) => {
      window.__frames.push(t);
      window.__raf = requestAnimationFrame(tick);
    };
    window.__raf = requestAnimationFrame(tick);
  });
  await act();
  const result = await page.evaluate(() => {
    cancelAnimationFrame(window.__raf);
    const gaps = window.__frames.slice(1).map((t, i) => t - window.__frames[i]);
    gaps.sort((a, b) => a - b);
    const total = gaps.reduce((a, b) => a + b, 0);
    return {
      帧数: gaps.length,
      每秒帧数: +((1000 * gaps.length) / total).toFixed(1),
      帧间隔中位数毫秒: Math.round(gaps[gaps.length >> 1]),
      帧间隔95分位毫秒: Math.round(gaps[Math.floor(gaps.length * 0.95)]),
      每帧三角形: Math.round(window.__triangles / gaps.length),
    };
  });
  console.log(label, JSON.stringify(result));
}

const box = await page.locator(".pl-viewport").boundingBox();
const [cx, cy] = [box.x + box.width / 2, box.y + box.height / 2];
await measure("转动", async () => {
  await page.mouse.move(cx, cy);
  await page.mouse.down({ button: "right" });
  for (let i = 0; i < 120; i++) {
    await page.mouse.move(cx + Math.sin(i / 20) * 300, cy + Math.cos(i / 15) * 60);
    await page.waitForTimeout(30);
  }
  await page.mouse.up({ button: "right" });
});
await measure("缩放", async () => {
  for (let i = 0; i < 60; i++) {
    await page.mouse.wheel(0, i < 30 ? -40 : 40);
    await page.waitForTimeout(50);
  }
});
await browser.close();
