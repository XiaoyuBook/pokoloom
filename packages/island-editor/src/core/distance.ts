/** 平方欧氏距离变换，先按列再按行，耗时与像素数成正比。 */
export function distanceTransform(grid: Float64Array, width: number, height: number): void {
  const longest = Math.max(width, height);
  const f = new Float64Array(longest);
  const hull = new Int32Array(longest);
  const edge = new Float64Array(longest + 1);
  const pass = (start: number, step: number, count: number) => {
    for (let i = 0; i < count; i++) f[i] = grid[start + i * step]!;
    let k = 0;
    hull[0] = 0;
    edge[0] = -Infinity;
    edge[1] = Infinity;
    for (let q = 1; q < count; q++) {
      const cross = (p: number) => (f[q]! + q * q - f[p]! - p * p) / (2 * (q - p));
      let at = cross(hull[k]!);
      while (at <= edge[k]!) at = cross(hull[--k]!);
      hull[++k] = q;
      edge[k] = at;
      edge[k + 1] = Infinity;
    }
    k = 0;
    for (let q = 0; q < count; q++) {
      while (edge[k + 1]! < q) k++;
      const p = hull[k]!;
      grid[start + q * step] = (q - p) * (q - p) + f[p]!;
    }
  };
  for (let x = 0; x < width; x++) pass(x, width, height);
  for (let y = 0; y < height; y++) pass(y * width, 1, width);
}
