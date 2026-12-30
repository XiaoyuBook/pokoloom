/**
 * 把一份整岛模型文件左右、前后对称地拼成 n×n 份，得到一座更大的岛，用来试大范围地形。
 * 相邻两份互为镜像，接缝处的地形是连着的。仓库里只放一份 128×128 的模拟扫描结果，
 * 大的在运行时拼出来，不入库。
 */
export function mirrorTile(source: string, n: number): string {
  const json = JSON.parse(source);
  const chunks: any[] = json.chunks;
  const east = chunks.map((c) => c.east);
  const south = chunks.map((c) => c.south);
  const [west, north] = [Math.min(...east), Math.min(...south)];
  const [width, depth] = [Math.max(...east) + 32 - west, Math.max(...south) + 32 - north];
  const flipRow = <T,>(row: string | T[]) =>
    typeof row === "string" ? [...row].reverse().join("") : [...row].reverse();
  const out: any[] = [];
  for (let tz = 0; tz < n; tz++) {
    for (let tx = 0; tx < n; tx++) {
      const [fx, fz] = [tx % 2 === 1, tz % 2 === 1];
      for (const c of chunks) {
        const [dx, dz] = [c.east - west, c.south - north];
        const at = {
          east: west + tx * width + (fx ? width - 32 - dx : dx),
          south: north + tz * depth + (fz ? depth - 32 - dz : dz),
        };
        const layer = (rows: (string | unknown[])[]) => {
          const r = fx ? rows.map(flipRow) : rows;
          return fz ? [...r].reverse() : r;
        };
        out.push({
          ...at,
          state: layer(c.state),
          surface: layer(c.surface),
          occupied: layer(c.occupied),
          height: layer(c.height),
          date: layer(c.date),
          conflicts: c.conflicts.map((k: any) => ({
            ...k,
            east: at.east + (fx ? 31 - (k.east - c.east) : k.east - c.east),
            south: at.south + (fz ? 31 - (k.south - c.south) : k.south - c.south),
          })),
        });
      }
    }
  }
  return JSON.stringify({ ...json, name: `${json.name}（拼成 ${n}×${n} 份）`, chunks: out });
}
