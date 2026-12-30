/**
 * 从模拟扫描的假岛拼出“默认岛＋用户数据”两份文件，用来看两层叠在一起的样子。
 * 只在运行时生成，不入库，也不是任何真实岛屿。
 *
 * 默认岛只留西边一大片，东南一角写成高度没量过的水面，其余当作没拍到；
 * 用户数据是中间几块，其中一片堆高了两格，一片是手动改正的。
 */
export function demoLayers(source: string): { preset: string; mine: string } {
  const json = JSON.parse(source);
  const chunks: any[] = json.chunks;
  const west = Math.min(...chunks.map((c) => c.east));
  const north = Math.min(...chunks.map((c) => c.south));
  const kept = (x: number, z: number) => x + 6 * Math.sin(z / 7) < 74 || (z < 40 && x < 96);
  const preset = chunks.map((c) => {
    const [cx, cz] = [c.east - west, c.south - north];
    const each = <T>(row: number, pick: (state: string, i: number) => T): T[] =>
      [...(c.state[row] as string)].map((s, i) => {
        const [x, z] = [cx + i, cz + row];
        const state = x > 100 && z > 84 ? "w" : s === "c" && kept(x, z) ? "c" : s === "x" ? "x" : "?";
        return pick(state, i);
      });
    const rows = [...Array(32).keys()];
    return {
      east: c.east,
      south: c.south,
      state: rows.map((r) => each(r, (s) => s).join("")),
      surface: rows.map((r) => each(r, (s, i) => (s === "c" ? c.surface[r][i] : "?")).join("")),
      height: rows.map((r) => each(r, (s, i) => (s === "c" ? c.height[r][i] : null))),
    };
  });
  const mine = chunks
    .filter((c) => c.east - west >= 32 && c.east - west < 96 && c.south - north >= 32 && c.south - north < 96)
    .map((c) => {
      const [cx, cz] = [c.east - west, c.south - north];
      const inside = (r: number, i: number, x: number, z: number, w: number, d: number) =>
        cx + i >= x && cx + i < x + w && cz + r >= z && cz + r < z + d;
      const seen = (r: number, i: number) => c.state[r][i] === "c";
      return {
        ...c,
        state: c.state.map((row: string, r: number) =>
          [...row].map((s, i) => (seen(r, i) && inside(r, i, 70, 60, 5, 4) ? "m" : s)).join(""),
        ),
        height: c.height.map((row: (number | null)[], r: number) =>
          row.map((h, i) =>
            seen(r, i) && (inside(r, i, 56, 56, 8, 8) || inside(r, i, 70, 60, 5, 4)) ? h! + 2 : h,
          ),
        ),
      };
    });
  return {
    preset: JSON.stringify({
      format: "pokoloom-default-island",
      format_version: "0.1",
      name: "默认岛（模拟）",
      chunk_size: 32,
      layers: [{ id: "open-air", chunks: preset }],
    }),
    mine: JSON.stringify({ ...json, name: "我的岛（模拟）", chunks: mine }),
  };
}
