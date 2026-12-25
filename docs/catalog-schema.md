# Pokopia 素材库 Schema、校验器与同步框架说明

本文档定义 PokoLoom 离线生成的语言无关素材目录契约 `catalog.json`（对应正式 Schema [catalog.schema.json](../schemas/catalog.schema.json)）、几何与施工许可边界、条目级来源追溯、原创合法样本集，以及面向 `Xzonn/PokemonPokopiaDatabase@63e362cb` 等已授权数据源的离线同步与校验流程。

> **运行时解耦原则**：`tools/catalog/` 是仅依赖 Python 3.10+ 标准库的离线工具，用于生成并校验确定性 `catalog.json`；未来 PokoLoom 软件本体（Rust Core 与桌面前端）仅消费标准 `catalog.json`，不依赖 Python 运行时。

---

## 1. 顶层结构与确定性规范

`catalog.json` 顶层包含以下必填字段：

| 字段 | 类型 / 固定值 | 说明 |
| --- | --- | --- |
| `schema_version` | `"1.0.0"` | 契约语义版本号 |
| `catalog_id` | `string` | 目录逻辑标识（如 `pokopia-original-sample`、`pokopia-xzonn-3.0.0`） |
| `catalog_version` | `string` | 目录内容版本（如 `1.0.0-sample`、`3.0.0+63e362cb`） |
| `geometry_authority` | `"catalog"` | **唯一几何真相源声明**：施工几何与放置规则以 Catalog 为准，外观资源包仅影响展示，不可改写施工几何 |
| `coordinate_system` | `object` | 固定 `{ "axes": ["width_x", "height_y", "depth_z"], "units": "grid_cell", "rotations_deg": [0, 90, 180, 270], "rotation_axis": "y_cw" }` |
| `sources` | `array<Source>` | 数据源清单（含 `source_id`、`name`、`license`、`kind`、`upstream_repo`、`upstream_commit`、`attribution`、`notes`） |
| `placeables` | `array<Placeable>` | 可放置方块、家具、栅栏与套组，按 `id` 字典序排列 |
| `items` | `array<Item>` | 基础原料、加工中间件、料理与其他非放置物品，按 `id` 字典序排列 |
| `recipes` | `array<Recipe>` | 一对多合成/料理/3D 打印配方表，按 `id` 字典序排列 |

### 确定性序列化约束

- 严禁写入生成时间戳、主机名、本机绝对路径或随机 ID。
- 统一采用 UTF-8（无 BOM）、2 空格缩进、`sort_keys=True`、LF 换行结尾，所有列表按稳定主键排序；对同一输入重复执行 `build` 字节级 diff 为空。

### 校验边界

Draft 2020-12 Schema 约束必填键、额外字段、类型、枚举和数量下限等结构规则。Python 校验器还检查跨条目引用、双向配方索引、几何计算、来源许可与内容合规，不能只靠 Schema 判定目录可用。测试环境有 `jsonschema` 4.x 时，全套测试会用标准引擎检查 Schema 本身，并与 Python 校验器对照同一组合法和非法样本；未安装时仅跳过该对照，不影响离线工具。

---

## 2. 核心实体与字段设计

### 2.1 全局唯一命名空间与来源追溯

- `placeables` 与 `items` 分表存储但共享全局唯一的 `id` 与 `official_id` 命名空间（两表互不相交），避免跨表重复定义或状态漂移。
- 三类条目（`placeables` / `items` / `recipes`）均强制携带：
  - `provenance`: `{ "source_id", "source_record_id", "license" }`，`source_id` 必须在 `sources` 中注册且 `license` 与数据源声明一致。
  - `unknown_fields`: 仅允许工具代码静态白名单内的额外客观结构化字段落入；对 `XzonnTsvSourceAdapter` 恒为 `{}`，不接受输入清单动态放宽。

### 2.2 几何计算与施工许可分离（Fail-Closed）

`placeables` 中的几何与施工许可严格分层，避免将“理论包围盒计算”误当作“游戏允许旋转或自动施工”：

- `dimensions`: `{ "width", "height", "depth" }`（均为正整数 `>= 1`）
- `footprint_cells`: 严格等于 `width * depth`
- `rotation`:
  - `mode`: `"unknown" | "none" | "2_way" | "4_way"`
  - `allowed_rotations`:
    - `unknown -> null`（缺乏朝向许可依据，施工器禁止假定可旋转）
    - `none -> [0]`
    - `2_way -> [0, 90]`
    - `4_way -> [0, 90, 180, 270]`
  - `bounds_by_deg`: 始终给出 `0 / 90 / 180 / 270` 四个角度的理论包围盒（`none` 四向均为 `(w, h, d)`；其余模式 `0/180` 为 `(w, h, d)`、`90/270` 为 `(d, h, w)`），仅作预览与理论占地计算。
- `placement_support`:
  - `install_type`: `"unknown" | "ground_standard" | "wall_mount" | "ceiling_mount" | "water_surface" | "multi_part_set" | "special_other"`
  - `auto_build_supported`: `bool`
  - `unsupported_reason`: `string | null`
  - **Fail-Closed 强不变量**：仅当同时满足 `install_type == "ground_standard"`、`rotation.mode != "unknown"`（`allowed_rotations` 非空）且具备与数据源匹配的许可证据时，才允许 `auto_build_supported: true` 且 `unsupported_reason: null`：
    - 原创样本（`original_sample`）使用 `verification.level == "sample_declared"` 演示许可（**不得**冒标实机核验 `hardware_l4`）；
    - 固定上游源（`upstream_pinned`）必须经实机 L4 核验（`verification.level == "hardware_l4"`），`upstream_static` / `unverified` 均禁止开启自动施工；
    - 合成夹具（`synthetic_fixture`）禁止开启自动施工。
    凡 `install_type == "unknown"`、特殊安装方式、多件套组或 `rotation.mode == "unknown"`，必须 `auto_build_supported: false` 且给出非空 `unsupported_reason`。

### 2.3 涂装、拼接与底层扩展预留

- `paint_parts` / `pattern_parts`: 升序去重的正整数部位集合（如 `[]`、`[1]`、`[1, 2, 3]`），保真上游部位语义。
- `linking`: `{ "adjustable": bool }`，忠实对应“可调整拼接方式”。
- 预留可选底层字段（为后续对接 `Pokopia-Editor` / `PokoHex` 与实机 L4 核验准备）：`searchable`、`collision_solid`、`terrain_class`（`natural_terrain | building_block | liquid | null`）、`building_dimensions`、`verification`（`unverified | sample_declared | upstream_static | hardware_l4`）。

### 2.4 一对多配方与通配材料 `0`

Python 版是 BOM 的离线参考实现。其他语言实现应复用 [BOM 用例](../tools/catalog/samples/bom.cases.json)：读取相对用例文件的 `catalog`，逐例传入 `demands`、可选的 `method_priority` 和 `recipe_overrides`，将完整结果与 `expected` 按 JSON 值比较。省略选项时按 `craft,print_3d,cook` 排序，默认无覆写。

- `recipes` 支持同一物品拥有多条配方（如同时具备每批 10 个的 `craft` 配方与单个产出的 `print_3d` 配方），并与 `placeables`/`items` 中的 `recipe_ids` 保持双向严格一致。
- 稳定规范化配方 ID：
  - 有源配方编号：`{method}:{output_item_id}:no_{source_recipe_no}`
  - 无源配方编号：`{method}:{output_item_id}:idx_{seq}`（按规范化产出量与排序后材料列表确定性分配）
- 材料项支持普通材料（`kind: "item"`）与上游料理通配占位符 `0`（`kind: "wildcard_any_ingredient"`, `item_id: null`, `wildcard_code: "0"`）。
- BOM 展开引擎（`expand_bom`）使用路径级 `visiting` 环检测：遇到自引用或间接环时自动回退至下一条无环替代配方，全路径成环记入 `cyclic_items`；在拓扑序上合并总需求后采用纯整数向上取整 `batches = (total_needed + output_quantity - 1) // output_quantity`，避免大整数浮点精度误差；无配方且标记为 `external_or_unmapped` 的条目保留所需数量并单独归入 `external_or_unmapped`，与已知基础原料 `base_materials` 清晰区分。Python 版使用任意精度整数继续计算；Rust 版（`crates/loom_core`）全程采用受检 `u64` 算术，需求汇总、填充体积、批次产出或原料累计超出 `u64::MAX` 时返回明确的 `arithmetic_overflow` 错误，不得回绕或截断。

---

## 3. 内容红线与本地资源包映射（`asset_key`）

- 仓库与 Release 仅包含纯文本客观结构化字段，严禁出现 `http(s)://` 链接、图像/3D 模型/音视频文件引用（如 `.png`、`.glb`）或图鉴介绍/剧情文本。
- 每个可放置物与物品仅保留稳定标识键 `asset_key`（正则 `^[a-z0-9_]+:[a-z0-9_/-]+$`）：
  - 原创样本集：`pokopia:sample/<id>`
  - Xzonn 上游源：`pokopia:item/<official_id>`
- 本地开发或自用图标包统一置于已被 `.gitignore` 忽略的 `resourcepacks/` 目录（如 `resourcepacks/<pack-name>/icons/items/item_<id>.png`），缺失时由软件原创简约默认外观兜底。

---

## 4. 数据源接入与固定版本完整性保护

### 4.1 原创合法样本集（`tools/catalog/samples/sample_source/`）

仓库内置原创自建样本集（`source.json`、`items.csv`、`placeables.csv`、`recipes.csv`）及其参考产物 `tools/catalog/samples/catalog.sample.json`，完整覆盖 `1×1×1` 批量方块、多涂装/彩绘部位、多格嵌套家具、4 向旋转占位变化、可调整拼接、墙面/套组禁自动施工、重名/缺译名/无配方告警、通配材料 `0` 以及带替代配方的自引用料理环。

### 4.2 接入已授权上游源 `Xzonn/PokemonPokopiaDatabase@63e362cb`

工具离线读取本地目录内的四张 TSV 表（`item.txt`、`item-placement.txt`、`item-recipe.txt`、`item-search.txt`），不内建联网抓取。只跳过完全空行，含制表符或空格的行仍需通过列数和字段校验；错误行号按源文件实际行数计算。

1. **6 列白名单 + 5 列零泄出剔除**：`item.txt` 仅提取 `编号`、`中文名`、`日文名`、`英文名`、`分类`、`标签`；静态已知排除列（`图标`、`图鉴说明`、`获得方式`、`交易价值`、`喜欢的类别`）在解析层直接丢弃，严禁写入 `unknown_fields`，报告仅记录被剔除列名与非空行数，绝不泄出任何单元格值；出现意外列直接报错拒绝。
2. **工具端可信基准校验（`--xzonn-mode pinned`，默认）**：内置 `Xzonn@63e362cb` 四表规范化 UTF-8+LF 内容的 SHA-256 摘要与精确记录数（3,919 / 1,760 / 2,569 / 1 行 207 个不同 ID），不允许输入目录自报版本绕过。任何截断、混版或内容篡改均在落盘前以退出码 `2` 终止，保留已有产物不变。
3. **测试夹具模式（`--xzonn-mode fixture`）**：仅用于离线单元测试最小合成夹具（`tools/catalog/samples/xzonn_fixture/`），产出数据源 `kind` 强制标为 `synthetic_fixture`。
4. **保守施工映射**：因 `item-placement.txt` 缺乏安装方式与朝向许可证据，`套组` 映射为 `install_type: "multi_part_set"`，其余映射为 `install_type: "unknown"`，旋转模式均为 `unknown`，统一禁用 `auto_build_supported`。

---

## 5. 命令行用法、告警与退出码

```bash
# 1. 从原创样本构建 catalog.json 与告警报告
python tools/catalog/cli.py build \
  --adapter local_csv \
  --input tools/catalog/samples/sample_source \
  --output tools/catalog/samples/catalog.sample.json

# 2. 校验已有 catalog.json
python tools/catalog/cli.py validate \
  --input tools/catalog/samples/catalog.sample.json

# 3. 从本地 Xzonn@63e362cb 目录构建（pinned 模式默认强制核验 SHA-256 与行数）
python tools/catalog/cli.py build \
  --adapter xzonn_tsv \
  --xzonn-mode pinned \
  --input <path-to-local-xzonn-data-dir> \
  --output <output-catalog.json> \
  --report <output-report.json>

# 4. 核算批量 BOM（支持多配方优先级与单品配方覆写）
python tools/catalog/cli.py bom \
  --input tools/catalog/samples/catalog.sample.json \
  --demand blk_brick=11 \
  --demand furn_table_2x1x2=1 \
  --method-priority craft,print_3d,cook
```

- `--method-priority` 只能指定一次，接受 `craft`、`print_3d`、`cook` 的非空有序子集，不能重复方式或留空段。未列方式排在最后，同优先级按配方 ID 排序。
- `--override blk_brick=print_3d:blk_brick:idx_1` 强制该物品只用指定配方。每种物品只能指定一次；即使本次不需要该物品，也检查物品、配方是否存在及产出是否匹配。未覆写的物品仍可改选无环配方；若需求因覆写成环无法展开，退出 `2`，不输出 BOM。

### 告警与退出码

- **POSIX 文件权限**：重建目录和报告时保留各自原有的普通权限位；新建文件按 `0666` 和当前 umask 创建。
- **告警（输出至 `stderr` 与可选 `--report`，不丢弃条目）**：`MISSING_TRANSLATION`、`NO_RECIPE`、`DUPLICATE_NAME`、`WILDCARD_INGREDIENT`、`RECIPE_CYCLE_DETECTED`。
- **退出码与拒覆盖保障**（四阶段管线，落盘先暂存全部临时文件并 `fsync`，先替换可选 `--report`、最后替换主 `catalog.json`；任何暂存/校验失败均清理临时文件且严格保护主 `catalog.json` 不被覆盖。注：若 `--report` 提交后主 `catalog.json` 替换失败，不提供跨文件回滚事务，仅保证主产物完好）：
  - `0`：成功
  - `1`：输入源缺失、不可读，或 `--output` / `--report` 与输入源存在路径冲突
  - `2`：固定版本完整性失配、表头/列宽/JSON 重复键错误、几何/许可/配方规则不闭合，或 JSON 解析、BOM 展开超过运行时递归深度限制。校验时配方环检测采用迭代遍历，深链可通过校验但不保证能递归展开。
  - `3`：红线合规违规（含 URL/媒体扩展名、非法 `asset_key` 或 `provenance.license` 失配）
