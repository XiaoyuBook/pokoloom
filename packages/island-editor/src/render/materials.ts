import { type Color, type DataTexture, DoubleSide, ShaderMaterial, Vector2 } from "three";

/** 物件外框的样式，写入实例颜色的 r 通道。 */
export const FRAME = { plan: 0, confirmed: 1, selected: 2 } as const;

const FRAME_VERTEX = /* glsl */ `
  varying vec3 vAt;
  varying vec3 vSize;
  varying vec3 vNormalLocal;
  varying float vStyle;
  void main() {
    vSize = vec3(length(instanceMatrix[0]), length(instanceMatrix[1]), length(instanceMatrix[2]));
    vAt = position * vSize;
    vNormalLocal = normal;
    #ifdef USE_INSTANCING_COLOR
      vStyle = instanceColor.r;
    #else
      vStyle = 0.0;
    #endif
    // 略微外扩，避免与模型表面重合闪烁。
    vec3 grown = position + (position - 0.5) * 0.008 / vSize;
    gl_Position = projectionMatrix * modelViewMatrix * instanceMatrix * vec4(grown, 1.0);
  }
`;

/**
 * 沿用施工图画法：计划是虚线框，现场已确认是实线框加顶面角标，
 * 选中是加粗亮框。三者不只靠颜色区分。
 */
export function frameMaterial(): ShaderMaterial {
  return new ShaderMaterial({
    transparent: true,
    depthWrite: false,
    polygonOffset: true,
    polygonOffsetFactor: -1,
    polygonOffsetUnits: -1,
    uniforms: { plan: { value: null }, confirmed: { value: null }, selected: { value: null } },
    vertexShader: FRAME_VERTEX,
    fragmentShader: /* glsl */ `
      uniform vec3 plan;
      uniform vec3 confirmed;
      uniform vec3 selected;
      varying vec3 vAt;
      varying vec3 vSize;
      varying vec3 vNormalLocal;
      varying float vStyle;
      void main() {
        vec3 n = abs(vNormalLocal);
        vec2 at = n.x > 0.5 ? vAt.zy : n.y > 0.5 ? vAt.xz : vAt.xy;
        vec2 size = n.x > 0.5 ? vSize.zy : n.y > 0.5 ? vSize.xz : vSize.xy;
        vec2 px = max(fwidth(at), 1e-5);
        vec2 edge = min(at, size - at) / px;
        float width = vStyle > 1.5 ? 2.6 : vStyle > 0.5 ? 1.6 : 1.1;
        vec2 line = 1.0 - smoothstep(width - 0.6, width + 0.6, edge);
        if (vStyle < 0.5) {
          // 太远时虚线会闪烁，过渡成连续细线。
          vec2 dash = 1.0 - smoothstep(0.28, 0.34, abs(fract(at * 3.0) - 0.5));
          line *= mix(dash.yx, vec2(0.6), smoothstep(0.08, 0.16, max(px.x, px.y)));
        }
        float alpha = max(line.x, line.y);
        float cell = min(1.0 / px.x, 1.0 / px.y);
        alpha *= vStyle > 1.5 ? 1.0 : smoothstep(3.0, 14.0, cell) * (vStyle > 0.5 ? 0.95 : 0.55);
        if (vStyle > 0.5 && vStyle < 1.5 && vNormalLocal.y > 0.5) {
          alpha = max(alpha, step(at.x + at.y, 0.34));
        }
        if (vStyle > 1.5) alpha = max(alpha, 0.16);
        if (alpha < 0.01) discard;
        gl_FragColor = vec4(vStyle > 1.5 ? selected : vStyle > 0.5 ? confirmed : plan, alpha);
        #include <colorspace_fragment>
      }
    `,
  });
}

/** 预览与冲突标记：合法为淡色实框，非法叠加交叉斜线。 */
export function markerMaterial(color: Color, options: { hatch: boolean; fill: number }) {
  return new ShaderMaterial({
    transparent: true,
    depthWrite: false,
    depthTest: !options.hatch,
    uniforms: {
      color: { value: color },
      hatch: { value: options.hatch ? 1 : 0 },
      fill: { value: options.fill },
    },
    vertexShader: FRAME_VERTEX,
    fragmentShader: /* glsl */ `
      uniform vec3 color;
      uniform float hatch;
      uniform float fill;
      varying vec3 vAt;
      varying vec3 vSize;
      varying vec3 vNormalLocal;
      void main() {
        vec3 n = abs(vNormalLocal);
        vec2 at = n.x > 0.5 ? vAt.zy : n.y > 0.5 ? vAt.xz : vAt.xy;
        vec2 size = n.x > 0.5 ? vSize.zy : n.y > 0.5 ? vSize.xz : vSize.xy;
        vec2 edge = min(at, size - at) / max(fwidth(at), 1e-5);
        float alpha = max(fill, 1.0 - smoothstep(1.6, 2.8, min(edge.x, edge.y)));
        if (hatch > 0.5) {
          vec2 d = vec2(at.x + at.y, at.x - at.y) * 2.0;
          vec2 l = abs(fract(d) - 0.5) / max(fwidth(d), 1e-5);
          alpha = max(alpha, 0.85 * (1.0 - smoothstep(0.6, 1.6, min(l.x, l.y))));
        }
        gl_FragColor = vec4(color, alpha);
        #include <colorspace_fragment>
      }
    `,
  });
}

/** 工作层网格。`cells` 每格一个像素：r 为现场状态，g 为区域。 */
export const CELL = {
  none: 0,
  unknown: 1,
  empty: 2,
  confirmed: 3,
  keep: 1,
  mustBeEmpty: 2,
} as const;

export function gridMaterial(size: Vector2, cells: DataTexture): ShaderMaterial {
  return new ShaderMaterial({
    transparent: true,
    depthWrite: false,
    side: DoubleSide,
    uniforms: {
      size: { value: size },
      cells: { value: cells },
      minor: { value: null },
      major: { value: null },
      muted: { value: null },
      confirmed: { value: null },
      surface: { value: null },
      veil: { value: 0 },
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
      uniform vec3 minor;
      uniform vec3 major;
      uniform vec3 muted;
      uniform vec3 confirmed;
      uniform vec3 surface;
      uniform float veil;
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
        vec4 c = vec4(surface, veil);
        if (cell.r == 1.0) c = over(c, muted, 0.08 + 0.4 * stripes((vAt.x + vAt.y) * 2.5, 0.1));
        if (cell.r == 3.0) c = over(c, confirmed, max(0.12, step(f.x + f.y, 0.34)));
        if (cell.g == 1.0) c = over(c, major, 0.55 * (1.0 - smoothstep(0.13, 0.17, length(fract(vAt * 2.0) - 0.5))));
        if (cell.g == 2.0) {
          float x = min(abs(f.x - f.y), abs(f.x + f.y - 1.0));
          c = over(c, major, 0.6 * (1.0 - smoothstep(0.03, 0.03 + fwidth(x), x)));
        }
        c = over(c, minor, lines(vAt, 1.0, 0.8));
        c = over(c, major, 0.55 * lines(vAt, 5.0, 1.0));
        if (c.a < 0.004) discard;
        gl_FragColor = c;
        #include <colorspace_fragment>
      }
    `,
  });
}
