import { vi } from "vitest";

/** jsdom 没有 WebGL。调用照收、什么也不画，让真实的画面代码能在测试里运行。`held` 记着还没释放的显存。 */
function fakeContext(canvas: HTMLCanvasElement, renderer: string, held: Map<unknown, string>): WebGL2RenderingContext {
  const codes = new Map<string, number>();
  const names = new Map<number, string>();
  const code = (name: string) => {
    let value = codes.get(name);
    if (value === undefined) {
      value = 0x10000 + codes.size;
      codes.set(name, value);
      names.set(value, name);
    }
    return value;
  };
  const parameter = (value: number): unknown => {
    const name = names.get(value) ?? "";
    if (name === "VERSION") return "WebGL 2.0";
    if (name === "SHADING_LANGUAGE_VERSION") return "WebGL GLSL ES 3.00";
    if (name === "RENDERER" || name === "VENDOR") return renderer;
    if (/_BOX$|^VIEWPORT$/.test(name)) return new Int32Array([0, 0, canvas.width, canvas.height]);
    return /^MAX_/.test(name) ? 1024 : 0;
  };
  const answers: Record<string, (...args: never[]) => unknown> = {
    getParameter: parameter,
    getExtension: (name: string) => (name === "WEBGL_lose_context" ? { loseContext() {} } : null),
    getSupportedExtensions: () => [],
    getContextAttributes: () => ({ alpha: true, antialias: true }),
    getShaderPrecisionFormat: () => ({ precision: 23, rangeMin: 127, rangeMax: 127 }),
    getShaderParameter: () => true,
    getProgramParameter: (_: unknown, which: number) => (/^ACTIVE_/.test(names.get(which) ?? "") ? 0 : true),
    getShaderInfoLog: () => "",
    getProgramInfoLog: () => "",
    checkFramebufferStatus: () => code("FRAMEBUFFER_COMPLETE"),
    getError: () => 0,
    isContextLost: () => false,
  };
  return new Proxy({} as WebGL2RenderingContext, {
    get(_, key) {
      if (key === "canvas") return canvas;
      if (typeof key !== "string") return undefined;
      if (/^[A-Z][A-Z\d_]*$/.test(key)) return code(key);
      if (key.startsWith("drawingBuffer")) return key.endsWith("Width") ? canvas.width : canvas.height;
      if (/^create/.test(key)) {
        return () => {
          const made = {};
          held.set(made, key.slice("create".length));
          return made;
        };
      }
      if (/^delete/.test(key)) return (made: unknown) => void held.delete(made);
      return answers[key] ?? (key === "getUniformLocation" ? () => ({}) : () => undefined);
    },
  });
}

/** 二维画布同样只收不画，读出来是透明的。 */
function flatContext(): CanvasRenderingContext2D {
  const image = (width: number, height: number) => ({
    width,
    height,
    data: new Uint8ClampedArray(width * height * 4),
  });
  const answers: Record<string, unknown> = {
    getImageData: (_x: number, _y: number, width: number, height: number) => image(width, height),
    createImageData: image,
    createLinearGradient: () => ({ addColorStop() {} }),
    createRadialGradient: () => ({ addColorStop() {} }),
    measureText: (text: string) => ({ width: text.length * 10 }),
  };
  return new Proxy(answers, {
    get: (known, key) => known[key as string] ?? (() => undefined),
  }) as unknown as CanvasRenderingContext2D;
}

export interface FakeBrowser {
  /** 等着执行的动画帧和定时器有多少个。 */
  pending: () => number;
  /** 让时间过去这么多秒，期间的动画帧和定时器照常执行。 */
  run: (seconds: number) => void;
  /** 元素的尺寸变了。 */
  resized: () => void;
  /** 占着没有释放的贴图、缓冲和着色器，每个写出是哪一种。 */
  held: () => string[];
}

/**
 * 装上假画布和假时钟。用 `vi.useRealTimers()`、`vi.unstubAllGlobals()` 和 `vi.restoreAllMocks()` 还原。
 * `calm` 是系统要求减少动态效果，`renderer` 是显卡的名字，`density` 是屏幕的像素比。
 */
export function fakeBrowser({ calm = false, renderer = "test", density = 1 } = {}): FakeBrowser {
  vi.useFakeTimers({
    toFake: ["performance", "requestAnimationFrame", "cancelAnimationFrame", "setTimeout", "clearTimeout"],
  });
  vi.stubGlobal("matchMedia", () => ({ matches: calm, addEventListener() {}, removeEventListener() {} }));
  const watching = new Set<() => void>();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      readonly #notify: () => void;
      constructor(notify: () => void) {
        this.#notify = notify;
      }
      observe() {
        watching.add(this.#notify);
      }
      disconnect() {
        watching.delete(this.#notify);
      }
    },
  );
  vi.stubGlobal("devicePixelRatio", density);
  const held = new Map<unknown, string>();
  const contexts = new WeakMap<HTMLCanvasElement, unknown>();
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(function (
    this: HTMLCanvasElement,
    kind: string,
  ) {
    if (!contexts.has(this)) {
      contexts.set(this, kind === "2d" ? flatContext() : fakeContext(this, renderer, held));
    }
    return contexts.get(this) as never;
  });
  vi.spyOn(HTMLCanvasElement.prototype, "toBlob").mockImplementation((done) => {
    setTimeout(() => done(new Blob(["png"], { type: "image/png" })), 1);
  });
  Object.assign(HTMLCanvasElement.prototype, { setPointerCapture() {}, hasPointerCapture: () => true, releasePointerCapture() {} });
  return {
    pending: () => vi.getTimerCount(),
    run: (seconds) => vi.advanceTimersByTime(seconds * 1000),
    resized: () => {
      for (const notify of watching) notify();
    },
    held: () => [...held.values()].sort(),
  };
}
