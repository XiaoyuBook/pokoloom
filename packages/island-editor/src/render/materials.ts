import {
  Color,
  type DataTexture,
  DoubleSide,
  GreaterDepth,
  LessEqualDepth,
  ShaderMaterial,
  Vector2,
} from "three";

/**
 * 画面里标记的颜色，白天和夜里都一样，在草地、沙滩和海面上都看得清；
 * 样式表里的图例（`--pl-mark-*`）与这里保持一致。
 */
export const MARK = {
  plan: "#d96a00",
  confirmed: "#00705a",
  selected: "#ffffff",
  danger: "#e0313a",
  ok: "#ffffff",
  shade: "#23404a",
} as const;

/** 物件外框的样式，写入实例颜色的 r 通道。 */
export const FRAME = {
  plan: new Color(0, 0, 0),
  confirmed: new Color(1, 0, 0),
  selected: new Color(2, 0, 0),
} as const;

const FRAME_VERTEX = /* glsl */ `
  varying vec3 vAt;
  varying vec3 vSize;
  varying vec3 vNormalLocal;
  varying float vStyle;
  void main() {
    vSize = vec3(length(instanceMatrix[0]), length(instanceMatrix[1]), length(instanceMatrix[2]));
    vAt = position * vSize;
    vNormalLocal = normal;
    vStyle = instanceColor.r;
    // 略微外扩，避免与模型表面重合闪烁。
    vec3 grown = position + (position - 0.5) * 0.012 / vSize;
    gl_Position = projectionMatrix * modelViewMatrix * instanceMatrix * vec4(grown, 1.0);
  }
`;
/** 面内坐标、面的尺寸，以及离最近一条边有几个像素。 */
const FACE = /* glsl */ `
  varying vec3 vAt;
  varying vec3 vSize;
  varying vec3 vNormalLocal;
  void face(out vec2 at, out vec2 size, out vec2 px) {
    vec3 n = abs(vNormalLocal);
    at = n.x > 0.5 ? vAt.zy : n.y > 0.5 ? vAt.xz : vAt.xy;
    size = n.x > 0.5 ? vSize.zy : n.y > 0.5 ? vSize.xz : vSize.xy;
    px = max(fwidth(at), 1e-5);
  }
`;

/**
 * 沿用施工图画法：计划是虚线框，现场已确认是实线框加顶面角标，
 * 选中是加粗亮框。三者不只靠颜色区分。线外侧衬一道深色，亮的草地上也看得清。
 */
export function frameMaterial(): ShaderMaterial {
  return new ShaderMaterial({
    transparent: true,
    depthWrite: false,
    polygonOffset: true,
    polygonOffsetFactor: -1,
    polygonOffsetUnits: -1,
    uniforms: {
      plan: { value: new Color(MARK.plan) },
      confirmed: { value: new Color(MARK.confirmed) },
      selected: { value: new Color(MARK.selected) },
      shade: { value: new Color(MARK.shade) },
    },
    vertexShader: FRAME_VERTEX,
    fragmentShader: /* glsl */ `
      uniform vec3 plan;
      uniform vec3 confirmed;
      uniform vec3 selected;
      uniform vec3 shade;
      varying float vStyle;
      ${FACE}
      void main() {
        vec2 at, size, px;
        face(at, size, px);
        vec2 edge = min(at, size - at) / px;
        // 离得远时线也细，不把小方块整个盖住。
        float width = vStyle > 1.5 ? clamp(0.07 / max(px.x, px.y), 1.1, 3.2) : vStyle > 0.5 ? 2.0 : 1.6;
        vec2 line = 1.0 - smoothstep(width - 0.6, width + 0.6, edge);
        if (vStyle < 0.5) {
          // 太远时虚线会闪烁，过渡成连续细线。
          vec2 dash = 1.0 - smoothstep(0.28, 0.34, abs(fract(at * 3.0) - 0.5));
          line *= mix(dash.yx, vec2(0.6), smoothstep(0.08, 0.16, max(px.x, px.y)));
        }
        float alpha = max(line.x, line.y);
        float cell = min(1.0 / px.x, 1.0 / px.y);
        alpha *= vStyle > 1.5 ? 1.0 : smoothstep(3.0, 14.0, cell) * (vStyle > 0.5 ? 0.95 : 0.8);
        if (vStyle > 0.5 && vStyle < 1.5 && vNormalLocal.y > 0.5) {
          alpha = max(alpha, step(at.x + at.y, 0.34));
        }
        vec3 color = vStyle > 1.5 ? selected : vStyle > 0.5 ? confirmed : plan;
        if (vStyle > 1.5) {
          float under = 0.55 * (1.0 - smoothstep(width + 0.6, width * 1.5 + 0.9, min(edge.x, edge.y)));
          color = mix(shade, color, max(alpha, 1.0 - step(0.01, under)));
          alpha = max(max(alpha, under), 0.2);
        }
        if (alpha < 0.01) discard;
        gl_FragColor = vec4(color, alpha);
        #include <colorspace_fragment>
      }
    `,
  });
}

export interface MarkerOptions {
  readonly color: string;
  /** 面上叠加交叉斜线，表示不行。 */
  readonly hatch?: boolean;
  /** 面上淡淡铺一层的程度。 */
  readonly fill: number;
  /** 只画被挡住的部分，颜色更淡。 */
  readonly behind?: boolean;
}

/** 预览与冲突的标记盒。 */
export function markerMaterial({ color, hatch = false, fill, behind = false }: MarkerOptions) {
  return new ShaderMaterial({
    transparent: true,
    depthWrite: false,
    depthFunc: behind ? GreaterDepth : LessEqualDepth,
    polygonOffset: !behind,
    polygonOffsetFactor: -2,
    polygonOffsetUnits: -2,
    uniforms: {
      color: { value: new Color(color) },
      shade: { value: new Color(MARK.shade) },
      hatch: { value: hatch ? 1 : 0 },
      fill: { value: fill },
      strength: { value: behind ? 0.32 : 1 },
    },
    vertexShader: FRAME_VERTEX,
    fragmentShader: /* glsl */ `
      uniform vec3 color;
      uniform vec3 shade;
      uniform float hatch;
      uniform float fill;
      uniform float strength;
      ${FACE}
      void main() {
        vec2 at, size, px;
        face(at, size, px);
        vec2 edge = min(at, size - at) / px;
        float near = min(edge.x, edge.y);
        float width = clamp(0.055 / max(px.x, px.y), 0.9, 2.4);
        float line = 1.0 - smoothstep(width - 0.5, width + 0.6, near);
        if (hatch > 0.5) {
          vec2 d = vec2(at.x + at.y, at.x - at.y) * 2.0;
          vec2 l = abs(fract(d) - 0.5) / max(fwidth(d), 1e-5);
          line = max(line, 0.85 * (1.0 - smoothstep(0.6, 1.6, min(l.x, l.y))));
        }
        float under = 0.4 * (1.0 - smoothstep(width + 0.6, width * 1.6 + 0.8, near));
        // 白线外侧衬一道深色，再往里是淡淡的底色。
        gl_FragColor = vec4(under > max(line, fill) ? shade : color, max(max(line, under), fill) * strength);
        #include <colorspace_fragment>
      }
    `,
  });
}

/** 工作层上每格的状态：r 为现场状态，g 为区域。 */
export const CELL = {
  none: 0,
  unknown: 1,
  empty: 2,
  confirmed: 3,
  keep: 1,
  mustBeEmpty: 2,
} as const;

/** 工作层的网格与每格的现场状态。`cells` 每格一个像素。 */
export function layerMaterial(): ShaderMaterial {
  return new ShaderMaterial({
    transparent: true,
    depthWrite: false,
    side: DoubleSide,
    uniforms: {
      size: { value: new Vector2(1, 1) },
      cells: { value: null as DataTexture | null },
      line: { value: new Color("#ffffff") },
      ink: { value: new Color(MARK.shade) },
      confirmed: { value: new Color(MARK.confirmed) },
      /** 按层放置时画出格线，并衬一层底色把下面压暗一点。 */
      gridded: { value: 1 },
    },
    vertexShader: /* glsl */ `
      varying vec2 vAt;
      uniform vec2 size;
      void main() {
        vAt = uv * size;
        gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
      }
    `,
    fragmentShader: /* glsl */ `
      varying vec2 vAt;
      uniform vec2 size;
      uniform sampler2D cells;
      uniform vec3 line;
      uniform vec3 ink;
      uniform vec3 confirmed;
      uniform float gridded;
      float lines(vec2 at, float spacing, float width) {
        vec2 px = max(fwidth(at), 1e-5);
        vec2 d = abs(at - spacing * floor(at / spacing + 0.5)) / px;
        float l = 1.0 - smoothstep(width - 0.5, width + 0.5, min(d.x, d.y));
        return l * smoothstep(2.0, 9.0, spacing / max(px.x, px.y));
      }
      float stripes(float t, float width) {
        float d = abs(fract(t) - 0.5);
        return 1.0 - smoothstep(width, width + max(fwidth(t), 1e-4), d);
      }
      vec4 over(vec4 base, vec3 color, float a) {
        float alpha = a + base.a * (1.0 - a);
        return vec4(mix(base.rgb * base.a, color, a) / max(alpha, 1e-4), alpha);
      }
      void main() {
        vec4 cell = floor(texture2D(cells, (floor(vAt) + 0.5) / size) * 255.0 + 0.5);
        vec2 f = fract(vAt);
        vec4 c = vec4(ink, 0.2 * gridded);
        if (cell.r == 1.0) c = over(c, ink, 0.1 + 0.5 * stripes((vAt.x + vAt.y) * 2.5, 0.12));
        if (cell.r == 3.0) c = over(c, confirmed, max(0.2, step(f.x + f.y, 0.34)));
        if (cell.g == 1.0) c = over(c, line, 0.8 * (1.0 - smoothstep(0.13, 0.17, length(fract(vAt * 2.0) - 0.5))));
        if (cell.g == 2.0) {
          float x = min(abs(f.x - f.y), abs(f.x + f.y - 1.0));
          c = over(c, line, 0.85 * (1.0 - smoothstep(0.03, 0.03 + fwidth(x), x)));
        }
        c = over(c, line, 0.55 * gridded * lines(vAt, 1.0, 0.8));
        c = over(c, line, 0.9 * gridded * lines(vAt, 8.0, 1.2));
        if (c.a < 0.004) discard;
        gl_FragColor = c;
        #include <colorspace_fragment>
      }
    `,
  });
}
