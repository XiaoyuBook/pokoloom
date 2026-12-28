# 岛屿编辑器

在一座三维小岛上规划建筑的 React 组件，读写 [Blueprint JSON 1.0.0](../../docs/blueprint-schema.md)。它只修改计划，不发送任何设备输入；“从规划中删除”与实机拆除无关。

```bash
npm ci
npm run dev        # 演示页
npm run typecheck && npm test && npm run build
```

演示页默认只用仓库里的样本目录。本机有完整目录和图标包时，用环境变量指出它们所在的仓库根目录，演示页会读取其中的 `local-assets/catalog/catalog.json`，以及 `resourcepacks/` 里第一个带 `pack.json` 的文件夹。这两处都已被 git 忽略，构建时也不会带上：

```bash
POKOLOOM_LOCAL_ROOT=/path/to/pokoloom npm run dev
```

## 使用

```tsx
import { EditorSession, IslandEditor, readCatalog } from "@pokoloom/island-editor";
import "@pokoloom/island-editor/style.css";

// 会话放在组件外，切换页面后计划和撤销记录仍在。
const session = EditorSession.island(readCatalog(catalogJson));
<IslandEditor session={session} host={host} assetPack={source} />;
```

- `EditorSession.island()` 从示意小岛开始，`EditorSession.empty(catalog, size)` 从空白平台开始。
- `host` 提供打开、保存、新建和选择素材包文件夹，默认使用浏览器文件框。桌面软件可换成系统对话框，也可以自己更换会话。`beforeModal` 可选，编辑器在弹出「新建规划」之前等它完成；它失败时不弹出，由宿主说明原因；若返回清理函数，则在对话框关闭或组件卸载时调用以解除后端封锁。
- `session.setSite({ confirmed, empty })` 传入现场核对结果。没有列出的格子一律按未知显示，不会当成空地或已完成；`confirmed` 只表示采集时确认该格已有方块。更换或导入新计划后，宿主应重新提供匹配现场数据或调用 `setSite(null)` 清除旧数据。
- 只需要规则、不需要画面时，从 `@pokoloom/island-editor/core` 导入，它不依赖 React 和 Three.js。
- 本组件的检查用于即时提示。施工前仍须用 `loom_core` 校验蓝图和目录。

## 操作

规划的宽或深超过 48 格时，先俯瞰全岛，再到一块 32×32 的地里建造。不超过 48 格的规划整个就是一块地。

| 操作 | 鼠标 | 键盘 |
| --- | --- | --- |
| 去一处地方建造 | 点岛面、地名或小地图，或对准那里一直放大 | Tab 到地名后回车 |
| 回到全岛 | 「全岛」按钮，或一直缩小 | Esc |
| 挪到旁边的地块 | 地块四边的箭头，或拖动小地图 | Tab 到箭头后回车 |
| 放一个，连着放 | 点一下，按住拖动 | 方向键移动光标，回车放下 |
| 铺一片 | 选「铺一片」后拖出区域 | G，两次回车定两个角 |
| 选择、搬动、框选 | 选「选择」后点、拖、按住 Shift 拖 | V，方向键搬动，Ctrl+A 全选 |
| 擦除 | 选「擦除」后点或拖 | X；选中后按 Delete |
| 旋转物件 | | R，反向 Shift+R |
| 换物件 | 物件列表、快捷栏 | 1 到 9 |
| 换工作层 | 「按层放」后拖动高度标尺 | PageUp、PageDown |
| 转动、平移、缩放镜头 | 右键拖动、中键拖动、滚轮 | Q 和 E、W A S D、+ 和 − |
| 复位视角、俯视 | 「复位」「俯视」 | Home、T |

拖动连着放的一整笔算一步撤销。拖到一半按 Esc，这一次拖动做的全部收回。

## 示意小岛

小岛由 `src/core/island.ts` 用固定种子生成，大小 160×64×160，布局是原创的，不对应游戏里的任何区域，也不代表你岛上的实际地形。

- 地形是规划时的障碍：不能把物件埋进地里，可以填水。岛上的草木石头只是装饰，规划物件占了位置就让开，也可以整体隐藏。
- 地形不写进蓝图。打开的蓝图恰好是 160×64×160、又没有物件埋在地里时，按在岛上规划的显示，否则当作空白平台。蓝图是否有效与地形无关，判定始终与 `loom_core` 一致。
- 改动地形的生成方式会让已保存的规划埋进地里或悬空。`test/terrain.test.ts` 固定了它的校验值。

## 实地量出来的地

`EditorSession.field(catalog, readField(text))` 打开一块在游戏里量过的地，示例是 [`examples/field_test_site.json`](../../examples/field_test_site.json)，演示页选「施工场地（实地量出）」。

- `height`、`surface` 是俯视图，第一行最远。高度以宝可梦中心门前的地面为 0，与编辑器的 y 相同。没看清的格子写 `?`，打开后没有地面，现场状态是未知。
- `obstacles` 是栅栏、草木、家具等占着地面的东西，当成高一层的地形，规划时压上去会报重叠。它们的实际高度没有量，上方算未知。
- 场地坐标的 z 朝远处，与编辑器相反，用 `toEditor(x, z)` 换算。
- 这份数据只代表量的那一刻。地形不写进蓝图，施工前仍须重新核对现场。

## 坐标

x 向右，y 向上，z 朝向复位视角的近侧。物件的 `at` 是旋转后占地的最小角。角度按俯视顺时针计算，Three.js 绕 y 的正角是逆时针，所以换算时取负，只在 `src/render/orientation.ts` 处理一次。

默认模型 0° 时正面朝 +z。目录没有定义正面，这是显示上的约定，尚未与游戏画面核对。

## 素材包（实验，格式 0.1）

素材包是一个本地文件夹，根目录放 `pack.json`。[`demo/sample-pack`](demo/sample-pack) 是完全原创的最小示例。

```json
{
  "format": "pokoloom-asset-pack",
  "format_version": "0.1",
  "name": "我的素材",
  "assets": {
    "pokopia:sample/blk_brick": { "texture": "textures/brick.png" },
    "pokopia:sample/wall_lamp_01": { "model": "models/lamp.gltf" },
    "pokopia:sample/blk_paint_tile": { "color": "#7fa3a0" }
  }
}
```

键是素材目录里的 `asset_key`，每项至少写一个字段：

| 字段 | 内容 |
| --- | --- |
| `color` | `#RRGGBB` 主色，与贴图或模型同时使用时相乘 |
| `texture` | png、jpg 或 webp，边长不超过 4096 像素。每格铺一次，与 `model` 同时出现时忽略 |
| `model` | glTF 2.0（`.gltf` 或 `.glb`），不超过 5 万个三角形，不支持动画、Draco 和 KTX2 |

- 素材包只影响外观。模型等比缩放到目录尺寸内，底面居中，正面应朝 +z；出现尺寸、旋转等其他字段时，该项无效。
- 路径只能是包内相对路径。网址、绝对路径、盘符、反斜杠和 `..` 都会被拒绝，glTF 内部引用同样检查。glTF 可以内嵌 base64 数据，`.glb` 必须自包含。单个文件不超过 32 MiB。
- 宿主页面设了 CSP 时，`connect-src` 要允许 `blob:` 和 `data:`：glTF 加载器用 `fetch` 读取内容，包内文件先转成 `blob:` 地址，内嵌的 base64 是 `data:` 地址。两者都只指向已在内存里的数据，不会联网。
- 桌面软件另外限制整个素材包：最多用到 4096 个文件、共 512 MiB，超出的部分退回默认外观。
- 某一项缺失或损坏时，对应物件退回默认外观，并在界面列出原因。
- 自己导入的素材请放在仓库已忽略的 `resourcepacks/`，不要提交。

### 图标资源包

同一个入口也接受只有图标的素材包，按 `pack.json` 的内容自动识别：

```json
{
  "schema_version": "resourcepack/0.1",
  "name": "我的图标",
  "asset_key_pattern": "pokopia:item/{id}",
  "icon_path_template": "icons/item_{id:04d}.png"
}
```

- 两个模板各含一个 `{id}` 或 `{id:0Nd}`（N 为 1 到 9，不足 N 位时补零），不支持其他写法。编号是不超过 9 位的数字。
- 路径检查与上面相同，图标只能是 png，单个不超过 2 MiB、边长不超过 1024 像素。
- 图标按需读取：只读列表里看得见的，跨页面和素材包同时最多读 6 个，移出画面后最多保留 200 个已读图标和 400 条缺图记录。
- 没有图标、图标损坏或过大时，用默认外观。一时没读到的，再次滚到时重试，同一个图标最多试 3 次。

图标在运行时按下面的顺序变成三维外观，结果只留在内存里。它只影响样子，尺寸、占格和旋转始终取自素材目录：

1. 图标画的是一整个方块时，把正面和顶面展开，铺到方块的六个面上。
2. 名称或分类能对上某种默认形体的（屋顶、楼梯、围栏、桌椅、灯、草木等），用那种形体，颜色取自图标。
3. 其余的按图标轮廓切成一块带白边的立牌，立在地上、贴在墙上或从顶上吊下来。

默认形体在 `src/render/shapes/`，全部由代码生成，只求看得出是哪一类东西，不复刻游戏里的模型。

不需要三维画面的列表可以从 `@pokoloom/island-editor/icons` 导入 `AssetIcon`、`useIconPack` 和 `useVisibleRows`，它不依赖 Three.js。宿主页面的 CSP 要在 `img-src` 里允许 `blob:`。
