# 整栋落位格式 0.1（`pokoloom-placement`）

把一张蓝图当成一个整体放到岛上：**蓝图 + 岛坐标 + 朝向**。它是计划之外的一条独立数据，不改蓝图本身，也不把岛的地形写进蓝图。Rust 实现在 `crates/auto_build/src/placed.rs`，编辑器里是 `packages/island-editor/src/core/placement.ts`。

落位只是“打算放在这里”，不是“已经放好”。它只用来出施工计划，不发送任何设备输入；施工前仍须按 [AGENTS.md](../AGENTS.md) 的实机安全底线逐步核对画面。

格式仍是实验版本（0.1）。

## 文件

UTF-8 JSON，对象不接受额外字段，所有字段必填。示例：[`examples/placement_house_on_test_site.json`](../examples/placement_house_on_test_site.json)，是把 [`examples/blueprint_house_5x5x5.json`](../examples/blueprint_house_5x5x5.json) 放在 [`examples/island_field_test_site.json`](../examples/island_field_test_site.json) 上，由岛编辑器导出。

| 字段 | 内容 |
| --- | --- |
| `format`、`format_version` | 固定为 `pokoloom-placement`、`0.1` |
| `island` | 落位时用的岛模型的 `format` 与 `format_version`。与现在的岛模型不一致时整条落位拒绝使用 |
| `at.east`、`at.south` | 占地（蓝图外框在地面上的矩形）**最西、最北一格**的岛坐标，整数 |
| `at.ground` | 落位时出发格的地面高度。与现在的岛模型对不上时拒绝使用，须重新落位 |
| `facing` | 朝向。首版只有 `south`：施工时镜头朝南 |
| `blueprint` | [Blueprint JSON 1.0.0](blueprint-schema.md)，原样放进来。必须是一张真的蓝图：别的版本、重复的键、网址或媒体文件名都会让整条落位被拒绝，也不会存盘 |

岛坐标见[岛模型格式](island-schema.md#坐标)：原点是宝可梦中心地面，`east` 向东、`south` 向南。

## 朝向与坐标换算

施工程序的坐标以**建筑近侧左角**为 `(0, 0)`，x 向右，z 朝远处（`Structure::cells_of`）。镜头朝南时，右手边是西，远处是南，所以：

- 建筑近侧左角是占地**最东、最北**的一格，岛坐标为 `(at.east + 宽 − 1, at.south)`。
- 施工坐标 `(x, z)` 的一格在岛上是 `east = at.east + 宽 − 1 − x`，`south = at.south + z`。蓝图的门如果开在近侧，放到岛上就朝北。
- **出发格**固定为近侧左角再往近处一格，即岛坐标 `(at.east + 宽 − 1, at.south − 1)`，等于不给场地时 `fly-plan` 默认的 `--start 0,-1`。
- 占地按蓝图的**外框**算，填充不得伸出外框。外框里没有方块的列（围院中间）不要求空着，规划会绕开其中的障碍和没量过的格。
- **近侧左角那一列**即使没有方块，也必须量过、空着（规划以它定位），但不要求与出发格一样高；有方块的列才要求一样高。

换算成 `fly-plan` 的输入（`placed::convert`）：

1. 在岛模型的 `sites` 里找**整个装得下占地和出发格**的实测场地。地面以上看清了几层（`clear_layers`）只记在场地里，所以不在任何场地里的地方不能落位。净空只认**现在还作数的**（见[岛模型格式](island-schema.md#实测场地的记录)）：重测以新的为准；旧记录没有日期、说法又不一时按最少的算并提示重测；量过以后地面变了的场地要重测；量场地时没看清的格不算量过。有几条记录都装得下时，从作数净空最多的试起，用第一条放得下的。
2. 场地文件就是把这块场地原样导出（`island_map::export_field`），不另拼一份。
3. `--at x,z`：`x = anchor.east − (at.east + 宽 − 1)`，`z = at.south − anchor.south`；`--start` 是 `x, z − 1`。

换算时就用现有的场地检查（`Field::lay`）确认放得下；`place --out` 要等规划也通过才写文件。

示例落位换算出来正是 [`examples/field_test_site.json`](../examples/field_test_site.json) 与 `--at 0,0 --start 0,-1`，计划与手填坐标逐步相同（`crates/auto_build/tests/placed.rs`）。

```bash
# 只做计算，不连设备。--out 写出 blueprint.json 与 field.json。
cargo run -p auto_build -- place --placement examples/placement_house_on_test_site.json \
  --island examples/island_field_test_site.json --out out
# 搭建：49 步，方块 87，预计 60 秒，能量约 13%
# 拆除：121 步，方块 87，预计 154 秒，能量约 52%
# 等同于 fly-plan --at 0,0 --start 0,-1
```

预计能量按 [`docs/hardware-measurements.md`](hardware-measurements.md#能量) 的估算式：飘浮每秒约 0.21%，每拆一块另加约 0.23%。超过 100% 就是一次做不完。

## 什么时候不能落位

只认**用户自己的岛数据里核实过的格**（`island_map::Island::verified`）：随软件发布的默认岛数据、没扫到或没看清的格、前后矛盾的格，一律不算量过。

| 情形 | 说明 |
| --- | --- |
| 不在量过的场地里 | 占地或出发格超出了 `sites` 里每一块场地，地面以上看清几层不知道 |
| 有没量过的格 | 占地或出发格里有自己没有核实过的格 |
| 有障碍 | 占地或出发格被东西占着 |
| 地面不一样高 | 占地里有与出发格不同高的地面 |
| 超出看清的层数 | 建筑高出场地现在还作数的净空。几条记录说法不一、分不出新旧时按最少的算，原因里会写明并提示重测 |
| 净空不再作数 | 量过净空以后场地里有格子的地面变了，要重新量这块场地 |
| 施工够不到 | 占地本身没问题，但飘浮施工要在占地外悬停的地方被障碍或没量过的格挡住，规划排不出搭或拆的顺序（`有方块够不到`、`没有找到飘浮可行的搭建顺序`）。**只有施工规划判得出** |
| 蓝图搭不了 | 超过 32 MB；不是 1.0.0、素材目录的标识或版本不合格式；外框或填充大小为零、坐标超出 32 位；定位点在外框以外；物件标识是空的；填充互相重叠；外框超过 128×64×128 或 16384 格；填充伸出外框；含实体、区域、多种材料或涂装；有悬空的一层、一层没有方块压在下一层上，或一层分成不相连的几块（只算边挨着边） |
| 落位过时 | `island` 的版本与现在的岛模型不同，或 `at.ground` 与现在量到的不同 |
| 场地导不出来 | 场地里有矛盾格、0–9 以外的高度、草地和泥路以外的地表；或者有格子读数是“被占”、`objects` 里却没有记下是什么 |

**“可以放”只有一个判定：施工规划算得出计划。** 编辑器在拖动时先做占地检查（表里前六种），立刻用红色斜线标出出问题的格并写明原因；这只是必要条件。建筑每停到一处占地没问题的地方，编辑器就把那里的落位交给施工规划，规划算得出计划才显示“可以放”、才能确认和导出；规划不肯时写出它的原因。初始位置也由规划选（`placed::first_fit`）：从各场地最北一排的最东头找起，给出第一处能出计划的地方。没有施工规划可问的宿主（浏览器里的演示页）只能拖动和看占地检查，确认不了，也导不出落位。

两边的一致由共用的表钉住，都在 `packages/island-editor/test/fixtures/`：

- [`placement-sweep.json`](../packages/island-editor/test/fixtures/placement-sweep.json)：示例房子放在示例场地里外每一个整格位置时规划的结论，由 `crates/auto_build/tests/placed.rs` 生成并逐字核对；编辑器的测试照它遍历，界面说可以放的恰好是其中能出计划的位置。
- [`placement-sweep-step.json`](../packages/island-editor/test/fixtures/placement-sweep-step.json)：一块原创小场地上两张蓝图（东西不对称且近侧左角那一列是空的、比净空高的柱子）的全格结论，覆盖“地面不一样高”和“超出看清的层数”。
- [`placement-cases.json`](../packages/island-editor/test/fixtures/placement-cases.json)：各种拒绝情形的代表位置。
- [`placement-blueprints.json`](../packages/island-editor/test/fixtures/placement-blueprints.json)：同一份蓝图两边收不收。

## 尚未包含

- 旋转、镜像、其他朝向，多栋同时落位，多种材料。
- 自选出发格。出发格被占或没量过时，现在只能把整栋挪开。
- `objects` 里的旧备注：某格后来改成了“没被占”、`objects` 里却还留着它的记录时，场地文件仍把它当障碍。编辑器的占地检查按格子读数看不出来，要等规划答复才知道；改掉 `objects` 里的旧记录即可。
- 初始位置的查找有工作量上限（`placed::first_fit`）：最多试规划 8 处，各次试的方块数合计不超过 4096（超过 4096 块的蓝图一处都不试），逐格检查的工作量也有上限。超过了就不代选，界面会说明，由用户自己拖。比每块场地的净空都高的蓝图直接答“没有地方”，不逐格去试。
- 读一张大蓝图本身要时间：`16×64×16` 这样到预算上限的蓝图，光是核对每层连成一片就要十几秒到几十秒，每问一次计划都要再算一遍。
- 地面低于宝可梦中心、或高于它 9 层以上的地方：场地文件的高度只有 0–9。
- 逐格的“地面以上看清几层”。现在只有整块场地一个数，扫描得到、没有场地记录的地方不能落位。
