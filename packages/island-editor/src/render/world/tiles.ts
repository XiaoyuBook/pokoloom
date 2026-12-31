import {
  DataArrayTexture,
  LinearFilter,
  LinearMipmapLinearFilter,
  RepeatWrapping,
  UnsignedByteType,
} from "three";

// 材质的细节纹理，全部在运行时画出来。存的是相对主色的明暗：128 表示不变，255 约为两倍。

const SIDE = 256;
/** 一张纹理铺满的格数。草土石的笔触跨格连续，看不出重复。 */
export const TILE_CELLS = 4;

const TILES = [
  "turf",
  "sand",
  "soil",
  "rock",
  "path",
  "leaf",
  "plank",
  "brick",
  "stone",
  "tile",
  "weave",
  "straw",
  "ore",
  "glass",
  "metal",
  "plain",
] as const;
export type Tile = (typeof TILES)[number];
export const tileIndex = (tile: Tile): number => TILES.indexOf(tile);

export function paintTiles(): DataArrayTexture {
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = SIDE;
  const context = canvas.getContext("2d", { willReadFrequently: true })!;
  const bytes = new Uint8Array(SIDE * SIDE * 4 * TILES.length);
  TILES.forEach((tile, i) => {
    context.globalAlpha = 1;
    context.fillStyle = tone(1);
    context.fillRect(0, 0, SIDE, SIDE);
    PAINT[tile](new Brush(context, dice(i * 7919 + 17)));
    bytes.set(context.getImageData(0, 0, SIDE, SIDE).data, i * SIDE * SIDE * 4);
  });
  const texture = new DataArrayTexture(bytes, SIDE, SIDE, TILES.length);
  texture.type = UnsignedByteType;
  texture.wrapS = texture.wrapT = RepeatWrapping;
  texture.magFilter = LinearFilter;
  texture.minFilter = LinearMipmapLinearFilter;
  texture.generateMipmaps = true;
  texture.anisotropy = 4;
  texture.needsUpdate = true;
  return texture;
}

/** `level` 是相对主色的倍数，`warm` 让颜色偏暖（正）或偏冷（负）。 */
function tone(level: number, warm = 0): string {
  const c = (v: number) => Math.round(Math.min(255, Math.max(0, 128 * level * v)));
  return `rgb(${c(1 + warm)} ${c(1)} ${c(1 - warm)})`;
}

/** 可重放的随机数。 */
function dice(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** 画出去的部分从对边接回来，纹理因此可以无缝平铺。 */
class Brush {
  constructor(
    readonly c: CanvasRenderingContext2D,
    readonly random: () => number,
  ) {}

  between(a: number, b: number): number {
    return a + (b - a) * this.random();
  }
  times(count: number, draw: (x: number, y: number) => void): void {
    for (let i = 0; i < count; i++) draw(this.random() * SIDE, this.random() * SIDE);
  }
  /** 在 (x, y) 处画，并在四周各补一份。`reach` 是图形能伸到的最远距离。 */
  wrap(x: number, y: number, reach: number, draw: (c: CanvasRenderingContext2D) => void): void {
    for (const dx of [-SIDE, 0, SIDE]) {
      for (const dy of [-SIDE, 0, SIDE]) {
        const [px, py] = [x + dx, y + dy];
        if (px + reach < 0 || px - reach > SIDE || py + reach < 0 || py - reach > SIDE) continue;
        this.c.save();
        this.c.translate(px, py);
        draw(this.c);
        this.c.restore();
      }
    }
  }
  blob(x: number, y: number, rx: number, ry: number, fill: string, alpha: number, turn = 0): void {
    this.wrap(x, y, Math.max(rx, ry) + 2, (c) => {
      c.globalAlpha = alpha;
      c.fillStyle = fill;
      c.beginPath();
      c.ellipse(0, 0, rx, ry, turn, 0, Math.PI * 2);
      c.fill();
    });
  }
  /** 边缘渐隐的色斑，用来打破大片纯色。 */
  haze(x: number, y: number, radius: number, fill: string, alpha: number): void {
    this.wrap(x, y, radius, (c) => {
      const g = c.createRadialGradient(0, 0, 0, 0, 0, radius);
      g.addColorStop(0, fill);
      g.addColorStop(1, fill.replace(")", " / 0)"));
      c.globalAlpha = alpha;
      c.fillStyle = g;
      c.fillRect(-radius, -radius, radius * 2, radius * 2);
    });
  }
  line(points: readonly (readonly [number, number])[], width: number, stroke: string, alpha: number) {
    const [[x, y]] = points as [[number, number]];
    const reach = Math.max(...points.map(([px, py]) => Math.hypot(px - x, py - y))) + width;
    this.wrap(x, y, reach, (c) => {
      c.globalAlpha = alpha;
      c.strokeStyle = stroke;
      c.lineWidth = width;
      c.lineCap = c.lineJoin = "round";
      c.beginPath();
      points.forEach(([px, py], i) => (i ? c.lineTo(px - x, py - y) : c.moveTo(0, 0)));
      c.stroke();
    });
  }
  /** 圆角矩形，带一道受光边和一道背光边。 */
  slab(x: number, y: number, w: number, h: number, r: number, level: number, warm = 0): void {
    this.wrap(x, y, w + h, (c) => {
      const path = (inset: number) => {
        c.beginPath();
        c.roundRect(inset, inset, w - inset * 2, h - inset * 2, Math.max(0, r - inset));
      };
      c.globalAlpha = 1;
      c.fillStyle = tone(level * 0.86, warm);
      path(0);
      c.fill();
      c.fillStyle = tone(level * 1.1, warm);
      c.save();
      path(0);
      c.clip();
      c.translate(-1.5, -2);
      path(0);
      c.fill();
      c.restore();
      c.fillStyle = tone(level, warm);
      path(2.2);
      c.fill();
    });
  }
}

const CELL = SIDE / TILE_CELLS;

function grain(b: Brush, count: number, size: number, strength: number): void {
  b.times(count, (x, y) => {
    const level = 1 + (b.random() - 0.5) * strength;
    b.blob(x, y, b.between(0.5, size), b.between(0.5, size), tone(level), 0.8);
  });
}

const PAINT: Record<Tile, (b: Brush) => void> = {
  turf(b) {
    b.times(26, (x, y) => b.haze(x, y, b.between(26, 60), tone(b.random() < 0.5 ? 0.9 : 1.1), 0.55));
    // 一簇簇短草，朝向大致相同。
    b.times(520, (x, y) => {
      const [length, lean] = [b.between(4, 9), b.between(-2.5, 2.5)];
      const level = b.random() < 0.46 ? b.between(0.8, 0.92) : b.between(1.08, 1.22);
      b.line([[x, y], [x + lean, y - length]], b.between(1.4, 2.6), tone(level, 0.02), 0.62);
    });
    b.times(60, (x, y) => {
      for (const k of [-1, 0, 1]) {
        b.line([[x, y], [x + k * 3.6, y - 7 + Math.abs(k) * 2]], 1.8, tone(0.76), 0.6);
      }
    });
  },
  sand(b) {
    b.times(18, (x, y) => b.haze(x, y, b.between(30, 64), tone(b.random() < 0.5 ? 0.94 : 1.05), 0.6));
    b.times(26, (x, y) => {
      const w = b.between(16, 40);
      b.line([[x, y], [x + w / 2, y - 3], [x + w, y]], 1.6, tone(0.9, 0.02), 0.5);
    });
    grain(b, 1200, 1.1, 0.42);
  },
  soil(b) {
    b.times(30, (x, y) => b.haze(x, y, b.between(18, 44), tone(b.random() < 0.55 ? 0.88 : 1.1), 0.6));
    b.times(110, (x, y) => {
      const w = b.between(5, 18);
      b.line([[x, y], [x + w, y + b.between(-2, 2)]], b.between(1.5, 3.4), tone(b.between(0.78, 0.92)), 0.55);
    });
    b.times(44, (x, y) => {
      const r = b.between(2.2, 5.6);
      b.blob(x, y + 1.6, r, r * 0.76, tone(0.74), 0.7);
      b.blob(x, y, r, r * 0.76, tone(1.2, -0.02), 0.85);
    });
    grain(b, 420, 1.3, 0.4);
  },
  rock(b) {
    // 沉积岩：深浅相间的横层，层间有错动和竖裂。
    let y = 0;
    while (y < SIDE - 6) {
      const h = Math.min(SIDE - y, b.between(9, 25));
      const level = b.between(0.9, 1.12);
      b.c.globalAlpha = 0.9;
      b.c.fillStyle = tone(level, b.between(-0.02, 0.03));
      b.c.fillRect(0, y, SIDE, h);
      b.c.fillStyle = tone(1.18, 0.02);
      b.c.globalAlpha = 0.55;
      b.c.fillRect(0, y, SIDE, 2.2);
      b.c.fillStyle = tone(0.72);
      b.c.globalAlpha = 0.5;
      b.c.fillRect(0, y + h - 2, SIDE, 2);
      y += h;
    }
    b.times(46, (x, at) => {
      const h = b.between(8, 26);
      const sway = b.between(-3, 3);
      b.line([[x, at], [x + sway, at + h / 2], [x - sway * 0.4, at + h]], b.between(1.4, 2.6), tone(0.7), 0.5);
    });
    b.times(34, (x, at) => {
      b.blob(x, at, b.between(7, 20), b.between(3, 7), tone(b.random() < 0.5 ? 0.86 : 1.14), 0.4);
    });
    grain(b, 380, 1.4, 0.36);
  },
  path(b) {
    // 大小不一的圆角铺石，四格一循环。
    b.c.globalAlpha = 1;
    b.c.fillStyle = tone(0.84, 0.03);
    b.c.fillRect(0, 0, SIDE, SIDE);
    const layout = [
      [0, 0, 2, 1], [2, 0, 1, 1], [3, 0, 1, 2], [0, 1, 1, 1], [1, 1, 2, 2],
      [0, 2, 1, 2], [3, 2, 1, 1], [1, 3, 1, 1], [2, 3, 2, 1],
    ] as const;
    for (const [x, y, w, h] of layout) {
      b.slab(x * CELL + 2, y * CELL + 2, w * CELL - 4, h * CELL - 4, 11, b.between(0.97, 1.06));
    }
    grain(b, 500, 1.2, 0.26);
  },
  leaf(b) {
    // 一片压一片的叶团，像瓦一样排开：上面一排盖住下面一排的根，露出来的是垂下的叶尖。
    // 贴到树上时图是上下颠倒的，所以这里叶尖朝上（纵坐标小的方向）。
    const [columns, rows] = [5, 7];
    const [w, h] = [SIDE / columns, SIDE / rows];
    const row = (k: number) =>
      Array.from({ length: columns }, (_, i) => ({
        x: (i + (k % 2) * 0.5 + b.between(-0.12, 0.12)) * w,
        y: k * h + b.between(-0.1, 0.1) * h,
        rx: w * b.between(0.56, 0.68),
        ry: h * b.between(1.02, 1.2),
        level: b.between(0.94, 1.16),
        lean: b.between(-0.12, 0.12),
      }));
    const scale = (c: CanvasRenderingContext2D, rx: number, ry: number) => {
      c.beginPath();
      c.moveTo(-rx, ry * 0.6);
      c.lineTo(-rx, 0);
      c.bezierCurveTo(-rx, -ry * 0.7, -rx * 0.42, -ry * 0.98, 0, -ry * 1.06);
      c.bezierCurveTo(rx * 0.42, -ry * 0.98, rx, -ry * 0.7, rx, 0);
      c.lineTo(rx, ry * 0.6);
      c.closePath();
    };
    const lay = (leaves: ReturnType<typeof row>, down = 0) => {
      for (const { x, y, rx, ry, level, lean } of leaves) {
        for (const dx of [-SIDE, 0, SIDE]) {
          const c = b.c;
          c.save();
          c.translate(x + dx, y + down);
          c.rotate(lean);
          // 叶尖在下面一排上投一道影子。
          c.globalAlpha = 0.5;
          c.fillStyle = tone(0.58);
          c.save();
          c.translate(0, -3.2);
          c.scale(1.05, 1.05);
          scale(c, rx, ry);
          c.fill();
          c.restore();
          // 叶尖受光，越往根上越暗。
          const fill = c.createLinearGradient(0, -ry, 0, ry * 0.6);
          fill.addColorStop(0, tone(level * 1.14, 0.03));
          fill.addColorStop(0.45, tone(level, 0.01));
          fill.addColorStop(1, tone(level * 0.78));
          c.globalAlpha = 1;
          c.fillStyle = fill;
          scale(c, rx, ry);
          c.fill();
          // 中间一道叶脉。
          c.globalAlpha = 0.28;
          c.strokeStyle = tone(level * 0.8);
          c.lineWidth = 1.6;
          c.lineCap = "round";
          c.beginPath();
          c.moveTo(0, -ry * 0.82);
          c.lineTo(0, ry * 0.2);
          c.stroke();
          c.restore();
        }
      }
    };
    const first = row(0);
    lay(first);
    for (let k = 1; k < rows; k++) lay(row(k));
    // 最上面一排接回最下面：再画一遍，盖住最后一排的根，上下才接得上。
    lay(first, SIDE);
    grain(b, 260, 1.3, 0.14);
  },
  plank(b) {
    const rows = 8;
    const h = SIDE / rows;
    for (let i = 0; i < rows; i++) {
      const shift = (i % 2) * CELL + (i % 4 > 1 ? CELL * 0.5 : 0);
      for (let k = 0; k < 2; k++) {
        const x = shift + k * CELL * 2;
        const level = b.between(0.9, 1.1);
        b.slab(x + 0.8, i * h + 0.8, CELL * 2 - 1.6, h - 1.6, 3, level, 0.01);
        for (let g = 0; g < 3; g++) {
          const y = i * h + b.between(6, h - 6);
          const from = x + b.between(6, CELL);
          const to = from + b.between(18, CELL);
          b.line([[from, y], [(from + to) / 2, y + b.between(-2, 2)], [to, y]], 1.4, tone(level * 0.84), 0.7);
        }
      }
    }
  },
  brick(b) {
    b.c.fillStyle = tone(1.24, -0.03);
    b.c.fillRect(0, 0, SIDE, SIDE);
    const h = CELL / 4;
    const w = CELL / 2;
    for (let row = 0; row < SIDE / h; row++) {
      for (let k = 0; k < SIDE / w; k++) {
        const x = k * w + (row % 2) * (w / 2);
        b.slab(x + 1.1, row * h + 1.1, w - 2.2, h - 2.2, 2.6, b.between(0.86, 1.06), b.between(-0.02, 0.03));
      }
    }
    grain(b, 260, 1, 0.3);
  },
  stone(b) {
    b.c.fillStyle = tone(0.74);
    b.c.fillRect(0, 0, SIDE, SIDE);
    const h = CELL / 2;
    for (let row = 0; row < SIDE / h; row++) {
      let x = (row % 2) * 18;
      const end = x + SIDE;
      while (x < end - 8) {
        const left = end - x;
        const w = left < 60 ? left : b.between(26, 46);
        b.slab(x + 1.2, row * h + 1.2, w - 2.4, h - 2.4, 6, b.between(0.88, 1.12), b.between(-0.02, 0.02));
        x += w;
      }
    }
    grain(b, 420, 1.3, 0.34);
  },
  tile(b) {
    b.c.fillStyle = tone(0.8);
    b.c.fillRect(0, 0, SIDE, SIDE);
    const w = CELL / 2;
    for (let y = 0; y < SIDE / w; y++) {
      for (let x = 0; x < SIDE / w; x++) {
        const level = (x + y) % 2 ? 0.95 : 1.07;
        b.slab(x * w + 0.9, y * w + 0.9, w - 1.8, w - 1.8, 3, level + b.between(-0.02, 0.02));
      }
    }
  },
  weave(b) {
    const s = 8;
    for (let y = 0; y < SIDE / s; y++) {
      for (let x = 0; x < SIDE / s; x++) {
        const over = (x + y) % 2 === 0;
        b.c.globalAlpha = 0.75;
        b.c.fillStyle = tone(over ? 1.07 : 0.92);
        b.c.fillRect(x * s, y * s, s, s);
        b.c.fillStyle = tone(over ? 0.95 : 1.04);
        b.c.fillRect(x * s + (over ? 0 : 3), y * s + (over ? 3 : 0), over ? s : 2, over ? 2 : s);
      }
    }
    b.times(14, (x, y) => b.haze(x, y, b.between(26, 56), tone(b.random() < 0.5 ? 0.94 : 1.05), 0.5));
  },
  straw(b) {
    b.times(900, (x, y) => {
      const turn = b.between(-0.5, 0.5) + (b.random() < 0.25 ? 1.2 : 0);
      const l = b.between(10, 30);
      const level = b.random() < 0.4 ? b.between(0.72, 0.88) : b.between(1.02, 1.24);
      b.line([[x, y], [x + Math.cos(turn) * l, y + Math.sin(turn) * l]], b.between(1.4, 2.8), tone(level, 0.03), 0.75);
    });
  },
  ore(b) {
    PAINT.rock(b);
    b.times(26, (x, y) => {
      const r = b.between(5, 10);
      b.blob(x, y + 2, r, r * 0.82, tone(0.6), 0.6);
      b.blob(x, y, r, r * 0.82, tone(1.5, 0.12), 0.95);
      b.blob(x - r * 0.25, y - r * 0.3, r * 0.4, r * 0.28, tone(1.95, 0.02), 0.9);
    });
  },
  glass(b) {
    b.times(16, (x, y) => b.haze(x, y, b.between(30, 70), tone(1.12, -0.03), 0.6));
    for (let y = 0; y < TILE_CELLS; y++) {
      for (let x = 0; x < TILE_CELLS; x++) {
        const [px, py] = [x * CELL, y * CELL];
        b.line([[px + 12, py + 34], [px + 34, py + 12]], 4.5, tone(1.6), 0.7);
        b.line([[px + 24, py + 42], [px + 42, py + 24]], 2.4, tone(1.5), 0.6);
      }
    }
  },
  metal(b) {
    b.times(150, (_, y) => {
      b.c.globalAlpha = 0.3;
      b.c.fillStyle = tone(b.random() < 0.5 ? 0.88 : 1.12);
      b.c.fillRect(0, y, SIDE, b.between(1, 2.6));
    });
    for (let y = 0; y < TILE_CELLS; y++) {
      for (let x = 0; x < TILE_CELLS; x++) {
        for (const [dx, dy] of [[9, 9], [CELL - 9, 9], [9, CELL - 9], [CELL - 9, CELL - 9]] as const) {
          b.blob(x * CELL + dx, y * CELL + dy + 1, 3, 3, tone(0.66), 0.9);
          b.blob(x * CELL + dx, y * CELL + dy, 2.6, 2.6, tone(1.26), 1);
        }
      }
    }
  },
  plain(b) {
    b.times(20, (x, y) => b.haze(x, y, b.between(26, 60), tone(b.random() < 0.5 ? 0.95 : 1.05), 0.6));
    grain(b, 420, 1.2, 0.2);
  },
};
