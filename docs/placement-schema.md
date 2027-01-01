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
| `blueprint` | [Blueprint JSON 1.0.0](blueprint-schema.md)，原样放进来 |

岛坐标见[岛模型格式](island-schema.md#坐标)：原点是宝可梦中心地面，`east` 向东、`south` 向南。

## 朝向与坐标换算

施工程序的坐标以**建筑近侧左角**为 `(0, 0)`，x 向右，z 朝远处（`Structure::cells_of`）。镜头朝南时，右手边是西，远处是南，所以：

- 建筑近侧左角是占地**最东、最北**的一格，岛坐标为 `(at.east + 宽 − 1, at.south)`。
- 施工坐标 `(x, z)` 的一格在岛上是 `east = at.east + 宽 − 1 − x`，`south = at.south + z`。蓝图的门如果开在近侧，放到岛上就朝北。
- **出发格**固定为近侧左角再往近处一格，即岛坐标 `(at.east + 宽 − 1, at.south − 1)`，等于不给场地时 `fly-plan` 默认的 `--start 0,-1`。

换算成 `fly-plan` 的输入（`placed::convert`）：

1. 在岛模型的 `sites` 里找一块**整个装得下占地和出发格**的实测场地。地面以上看清了几层（`clear_layers`）只记在场地里，所以不在任何场地里的地方不能落位。
2. 场地文件就是把这块场地原样导出（`island_map::export_field`），不另拼一份。
3. `--at x,z`：`x = anchor.east − (at.east + 宽 − 1)`，`z = at.south − anchor.south`；`--start` 是 `x, z − 1`。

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
| 超出看清的层数 | 建筑高出场地的 `clear_layers` |
| 蓝图搭不了 | 外框超过 128×64×128 或 16384 格；含实体、区域、多种材料或涂装；有悬空的一层，或一层分成不相连的几块 |
| 落位过时 | `island` 的版本与现在的岛模型不同，或 `at.ground` 与现在量到的不同 |
| 场地导不出来 | 场地里有矛盾格、0–9 以外的高度、草地和泥路以外的地表；或者有格子读数是“被占”、`objects` 里却没有记下是什么 |

编辑器在拖动时就检查前五种和蓝图的大部分限制，用红色斜线标出出问题的格并写明原因；出计划前施工规划从头再核一遍，以它为准。两边照同一张表核对：[`packages/island-editor/test/fixtures/placement-cases.json`](../packages/island-editor/test/fixtures/placement-cases.json)。

## 尚未包含

- 旋转、镜像、其他朝向，多栋同时落位，多种材料。
- 自选出发格。出发格被占或没量过时，现在只能把整栋挪开。
- 地面低于宝可梦中心、或高于它 9 层以上的地方：场地文件的高度只有 0–9。
- 逐格的“地面以上看清几层”。现在只有整块场地一个数，扫描得到、没有场地记录的地方不能落位。
