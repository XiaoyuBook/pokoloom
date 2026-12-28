# 蓝图契约 1.0.0

蓝图是待建计划，不是对现场的观测。用 `Blueprint::from_json_str` 读取，再用 `diagnose(&catalog)` 取得诊断。每个错误码最多保留最早的 1,000 条；完整数量在 `Diagnostics.error_total`（u64）中，超过上限时 `validate` 和 `capability` 的错误列表末尾追加一个 `errors_truncated` 标记（该标记不计入 `error_total`）。这两个入口对硬错误返回 `Err`，不能从失败结果取得施工许可。

硬错误用 `BlueprintError.code` 分类，`path` 定位字段，`message` 提供说明。调用方应比较错误码，不解析说明文字。例如 `keep_overlap` 表示计划占用了保留区。`rotation_unverified` 则是能力降级原因，不是硬错误。

## 文件与坐标

[正式 Schema](../schemas/blueprint.schema.json) 使用 Draft 2020-12。对象不接受额外字段，可选字段省略而非写 `null`。两类资产都拒绝解码后重复的键、超过 64 层的嵌套、键或值中的网址和媒体文件引用。`to_json_string` 按结构字段顺序输出 UTF-8、两空格缩进、LF 结尾；保留数组顺序，显式写出默认旋转和空涂装数组。

| 顶层字段 | 约束 |
| --- | --- |
| `schema_version` | 固定为 `1.0.0` |
| `catalog_ref` | `catalog_id` 和 `catalog_version` 逐字匹配当前目录；不以文件名匹配 |
| `bounds` | 容纳所有计划占用和区域的网格盒 `{min, size}` |
| `anchor` | 可选蓝图定位点，省略时取 `bounds.min`。显式指定时每轴都须满足 `min ≤ anchor < min + size`。 |
| `fills`、`entities`、`zones` | 必填数组，允许为空，分别表示填充、实体、意图区 |

点和尺寸均按 `width_x / height_y / depth_z` 表达，单位为一格。面对建筑正面时，x 向右，y 向上，z 朝向自己（近侧 z 最大），编辑器与自动施工都按此方向。点为非负 u32，尺寸为正 u32；各轴用受检加法计算上界。盒为半开区间 `[min, min + size)`，只有三个轴都存在正长度交集才重叠。以下沿 x 轴切片，另两轴相同：

```mermaid
flowchart LR
  A["甲占第 0、1 格：[0, 2)"] --> B{"乙的最小角"}
  B -->|"x = 2"| C["乙占 [2, 4)：仅贴面"]
  B -->|"x = 1"| D["乙占 [1, 3)：第 1 格重叠"]
```

- **填充**：`placeable_id` 只能引用目录中 1×1×1 的 placeable，不能引用 item。`bounds` 是整体填充盒。`rotation_deg` 默认为 0，与显式角度遵循相同的校验规则；每格应用相同的可选 `paint`。`Fill::cells()` 按 (y,z,x) 顺序惰性展开，x 最快变化。碰撞直接比较盒，不分配逐格数组。
- **实体**：`uid` 在蓝图内唯一，只用 ASCII 字母、数字、点、下划线和连字符，UTF-8 不得超过 128 字节；诊断路径使用 `entities[i]` 序号而不回显 uid。`placeable_id` 查目录。`rotation_deg` 必填，绕 y 顺时针（`y_cw`）取 0、90、180 或 270。`at` 是旋转后包围盒的最小角，并非游戏内转轴。尺寸只取 `rotation.bounds_by_deg`；理论尺寸不代表旋转已获授权。可调整拼接方式只查 `linking.adjustable`，不写入蓝图。
- **涂装**：每个填充或实体的 `paint[]` 中正整数 `part` 不重复。`color`（`#RRGGBB`）只能选 `paint_parts`，非空 `pattern` 只能选 `pattern_parts`；至少一项，两者并存须同时合法。
- **未核实扩展**：实体可带 `attach: {entity_uid, socket}`、`fine_offset`（三轴 i32）、`support_entity_uid`。引用允许前向声明，禁止自引用和悬空。扩展可往返，不参与几何求解，出现即禁施工（含全零偏移）。
- **区域**：每项为 `{kind, bounds}`。`keep`（保留）和 `must_be_empty`（须为空）不得彼此相交，也不得与计划占用相交。同类可重叠；`place` 可与其他区重叠，但不能抵消冲突。

## Schema 通过不等于可施工

先用 `Catalog::from_json_bytes` 加载通过校验的只读目录。匹配时，缺失条目、非法槽位、越界、重叠和引用错误都会使整图无效。填充和实体的旋转还要区分两种情况：

- **旋转未核实**（`allowed_rotations = null`）：仍按 `bounds_by_deg` 校验几何。若其余检查通过，`validate()` 和 `capability()` 均返回 `Ok`，允许编辑、预览和核算材料。条目和整图均为 `ViewOnly`，原因包含 `rotation_unverified`，不能离线或实机自动施工。
- **所选角度不在明确的允许列表中**：这是硬错误 `rotation_not_allowed`。例如允许列表为 `[0, 90]` 时，选择 180° 会使 `validate()` 和 `capability()` 返回 `Err`。

目录失配时仍可打开：只检查结构、红线、引用、锚点、区域、填充盒和实体落点；不借错误目录推算实体尺寸或涂装槽位。无论检查结果如何，失配都不允许施工。

| 等级 | 条目条件 | 整图规则 |
| --- | --- | --- |
| `HardwareAutoBuild` | 通过共同条件且为 `hardware_l4` | 非空，所有条目均为此级 |
| `OfflineSample` | 通过共同条件且为 `sample_declared`，只供离线测试 | 至少一个样本，其余为样本或实机级 |
| `ViewOnly` | 其他情况，包括套组、未核实扩展 | 空图、任一错误或任一条目不可施工 |

共同条件：目录匹配、校验无错误、所选角度在 `allowed_rotations` 内、`auto_build_supported=true`、安装类型为 `ground_standard`、非套组且无未核实扩展。诊断按填充再实体的顺序保留每项原因。能力只表示数据门槛，不是实机核验记录。

## 示例与反例

配合 [原创样本目录](../tools/catalog/samples/catalog.sample.json)，两份示例均为离线级：

- [M1 地面](../examples/blueprint_m1_ground_10x10.json)：10×1×10 的填充展开为 100 格。只把填充的宽改为 11 就越界。
- [四向长凳](../examples/blueprint_rotating_furniture.json)：2×1×1 的长凳转 90° 后为 1×1×2；把第二张的 z 改为 2 会与第四张重叠。若改为第 2 槽涂色，则因样本只开放第 1 槽而失败。

## 诊断计数与截断

`diagnose` 保持填充、实体、区域及各类几何冲突的相对发现顺序；它只返回保留的诊断，不自行追加 `errors_truncated`。每个错误码最多保留 `MAX_ERRORS_PER_CODE`（1,000）条，是否省略以 `error_total > errors.len() as u64()` 判断。`validate` 与 `capability` 在省略时才在返回的 `Err` 列表末尾追加唯一的 `errors_truncated`，其 `path` 固定为 `$`；调用方不得从 `message` 文本反推总数。

`capability.reasons` 保留所有出现过的错误码种类；截断只减少重复诊断，不改变原因种类，也不将 `errors_truncated` 作为原因或真实错误计数。`Diagnostics.error_total` 是 `u64`，表示所有真实错误（包括未列出的错误），直接构造 `Diagnostics` 或绑定该字段的调用方应使用 `u64`。
