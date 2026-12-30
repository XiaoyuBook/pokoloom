/** 随软件发布的默认岛，仓库里是 `data/default-island.json`。换数据后重新构建即可，不改代码。 */
const files = import.meta.glob<string>("../../../data/default-island.json", {
  query: "?raw",
  import: "default",
});

/** 文件内容。构建时没有这个文件则为 null。 */
export async function loadPreset(): Promise<string | null> {
  const load = Object.values(files)[0];
  return load ? load() : null;
}
