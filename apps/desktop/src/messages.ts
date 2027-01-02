/** 把后端错误码翻译成中文说明。只负责措辞，不做任何判断。 */

interface Message {
  title: string;
  /** 怎么处理。 */
  fix: string;
}

const CHECK_FILE = "确认选对了文件，或重新导出后再打开。";

const ISSUES: Record<string, Message> = {
  // 读取文件
  file_not_found: { title: "文件不存在", fix: "它可能已被移动或删除，重新选择一次。" },
  file_permission_denied: { title: "没有读取权限", fix: "检查文件权限，或换一个位置保存后再打开。" },
  file_read_failed: { title: "文件读取失败", fix: "确认文件没有被其他程序占用，磁盘仍已连接。" },
  file_too_large: { title: "文件超过 32 MB", fix: "正常的目录和蓝图远小于此，确认选对了文件。" },
  pack_path_forbidden: { title: "素材包里有不允许读取的文件", fix: "素材须放在所选文件夹之内，并使用支持的类型。" },
  pack_not_readable: { title: "素材包文件夹打不开", fix: "确认文件夹还在、有读取权限，再选一次。" },
  pack_too_large: { title: "素材包总共超过 512 MB", fix: "删掉用不到的模型和贴图，或降低贴图尺寸。" },
  pack_too_many_files: { title: "素材包用到的文件超过 4096 个", fix: "合并贴图，或把模型换成自包含的 .glb。" },
  // 保存
  blueprint_too_large: { title: "蓝图超过 32 MB，保存后会打不开", fix: "原文件没有改动。减少内容，或拆成几份再保存。" },
  catalog_not_open: { title: "还没有打开素材目录", fix: "先打开素材目录，再保存。" },
  catalog_ref_mismatch: { title: "规划与当前素材目录不匹配", fix: "换回这份规划所用的素材目录后再保存。" },
  file_write_denied: { title: "没有写入权限", fix: "文件可能是只读的，或正被其他程序占用。原文件没有改动，可以换个位置保存。" },
  disk_full: { title: "磁盘空间不足", fix: "原文件没有改动。清理空间，或换个位置保存。" },
  file_write_failed: { title: "文件没有写入", fix: "原文件没有改动。确认文件夹还在、磁盘仍已连接，再保存一次。" },
  // 输入设备与窗口关闭门禁
  port_unavailable: {
    title: "打不开这个串口",
    fix: "它可能已拔掉，或正被网页控制台等程序占用。关闭占用的程序，刷新后重选端口再连接。",
  },
  port_open_failed: { title: "串口打开失败", fix: "重新插拔连接线，刷新后重选端口再连接。" },
  port_list_failed: { title: "没能列出串口", fix: "稍后再刷新一次，或重新插拔设备。" },
  device_incompatible: { title: "这不是支持的 TwinJoy 固件", fix: "确认选对了端口，且开发板已刷入官方 TwinJoy v1.7。" },
  console_not_ready: { title: "主机还没有连接手柄", fix: "唤醒主机，确认手柄已配对，再重新连接。" },
  device_changed: { title: "设备中途重启或设置被改动", fix: "已停止控制。确认没有其他程序在操作设备，再重新连接。" },
  device_limits: { title: "设备不支持当前的上限设置", fix: "请反馈此问题，并附上设备固件版本。" },
  device_protocol: { title: "设备的回应无法识别", fix: "确认选对了端口。选对了仍出现时，重启开发板再连接。" },
  device_timeout: { title: "设备没有及时回应", fix: "检查连接线，或重启开发板后再连接。" },
  device_no_answer: {
    title: "这个端口上没有设备回应",
    fix: "已试过全部通信速率。确认设备类型和端口都选对了，开发板已通电并刷好固件，再重新连接。游戏画面若在动，请立即拔掉开发板的电。",
  },
  device_script_running: {
    title: "开发板正在运行自己的脚本，不接受任何输入",
    fix: "松键也不会执行。先停掉板载脚本或重启开发板，再重新连接。游戏画面若在动，请立即拔掉开发板的电。",
  },
  device_read_failed: {
    title: "读不到设备的回应",
    fix: "已停止控制并尝试松键。检查连接线或换一个 USB 口，再重新连接。",
  },
  port_reopen_failed: {
    title: "换通信速率时没能重新打开串口",
    fix: "检查连接线，确认没有其他程序占用这个串口，再重新连接。",
  },
  limit_too_short: {
    title: "动作时长上限太短，这个设备来不及按下",
    fix: "调大放置时的按住时长和单次移动时长上限，再重新连接。",
  },
  device_stopped: { title: "设备已停止控制", fix: "需要继续时重新连接。" },
  device_internal: { title: "控制程序出错", fix: "已停止控制。看游戏画面确认没有按键按着，再重新连接。" },
  link_lost: { title: "与设备的连接中断", fix: "检查连接线，刷新后重选端口再连接。" },
  connection_closed: { title: "设备已断开", fix: "重新连接后再试。" },
  device_busy: { title: "设备正忙", fix: "等当前操作完成后再试。" },
  device_occupied: {
    title: "自动施工正在使用设备",
    fix: "为避免挡住急停，施工期间不能弹出这个窗口。等施工完成或按急停后再试。",
  },
  action_unsupported: { title: "设备不支持这项操作", fix: "换用支持它的设备或固件。" },
  host_online: { title: "主机已经连接，不需要唤醒", fix: "可以直接操作。" },
  host_unpaired: { title: "还没有和主机配对", fix: "先用 TwinJoy 官方网页控制台完成配对。" },
  host_busy: { title: "开发板正在处理上一项操作", fix: "等几秒再试。" },
  host_refused: { title: "开发板拒绝了这项操作", fix: "重启开发板后再试。" },
  input_not_released: {
    title: "没能确认按键已松开",
    fix: "为避免按不到急停，没有弹出窗口。先断开输入设备，或直接断开它的电源，再试一次。",
  },
  closing: { title: "窗口正在关闭", fix: "完成或取消关闭提示后再操作。" },
  page_reloaded: { title: "页面已重新载入", fix: "刚才的操作已取消，请在新页面重新发起。" },
  // 虚拟手柄
  pad_input_failed: {
    title: "不能接管键盘和鼠标",
    fix: "再打开一次。仍不行时，看看是不是安全软件拦住了 PokoLoom。",
  },
  pad_window_failed: { title: "浮窗没有打开", fix: "再打开一次。仍不行时，重启 PokoLoom。" },
  pad_config_invalid: { title: "键位设置里有不能用的内容", fix: "恢复默认键位，再打开一次。" },
  pad_paused: { title: "虚拟手柄已暂停", fix: "原因写在浮窗上，处理后单击它继续。" },
  pad_closed: { title: "虚拟手柄已关闭", fix: "重新打开后再操作。" },
  // 自动施工一次动作的结果
  action_completed: { title: "动作已做完，松键指令已写出", fix: "看画面确认结果。" },
  move_accepted: { title: "设备已接受指针位移", fix: "看画面确认指针的位置。" },
  action_skipped: { title: "剩余时间不足，这次没有按下", fix: "看画面确认位置没有变，再重新执行这一步。" },
  action_interrupted: { title: "动作中途停止", fix: "不能确定有没有生效。看画面核对这一格，再决定是否继续。" },
  // 采集画面
  window_minimized: { title: "OBS 窗口已最小化", fix: "最小化时没有画面。还原窗口后重新开始，窗口可以被其他窗口挡住。" },
  window_closed: { title: "OBS 窗口已关闭", fix: "在 OBS 里重新打开窗口投影，刷新来源后再开始。" },
  window_open_failed: { title: "没能采集这个窗口", fix: "刷新来源后重选。仍不行时，在 OBS 里重新打开窗口投影。" },
  capture_device_unavailable: {
    title: "采集卡没有打开",
    fix: "它可能正被 OBS 等程序占用，或已拔掉。要和 OBS 同时使用，请在 OBS 里打开窗口投影，再选 OBS 窗口。",
  },
  source_lost: { title: "与画面来源的连接断开", fix: "检查采集卡的连接线和主机，刷新来源后重新开始。" },
  frames_stopped: { title: "超过 5 秒没有新画面，已停止采集", fix: "确认主机没有休眠、OBS 仍在运行，再重新开始。" },
  source_outdated: { title: "来源列表已经变化", fix: "刷新来源后重选。" },
  capture_not_released: {
    title: "没能确认采集设备是否已释放",
    fix: "能正常打开就不用处理；PokoLoom 或 OBS 打不开它时，再重启 PokoLoom。",
  },
  capture_open_timeout: { title: "打开设备超过 5 秒没有回应", fix: "检查采集卡的连接线，或改用 OBS 窗口。" },
  capture_internal: { title: "采集画面出错", fix: "重新开始。反复出现时请反馈。" },
  // 岛数据
  island_invalid: {
    title: "这不是能用的扫描结果",
    fix: "选择扫岛程序写出的岛模型文件。总图表格和默认岛文件不能在这里导入；坐标或高度离谱的文件也不收。",
  },
  my_island_invalid: {
    title: "本机保存的扫描数据读不出来",
    fix: "文件没有改动。可以清空扫描数据（会改名留底）后重新导入。",
  },
  placement_invalid: {
    title: "这不是能用的落位",
    fix: "落位要在岛上放好并确认之后再导出。",
  },
  // 文件格式
  invalid_json: { title: "不是有效的 JSON 文件", fix: CHECK_FILE },
  invalid_unicode: { title: "文件里有损坏的文字编码", fix: CHECK_FILE },
  json_depth: { title: "数据嵌套过深", fix: CHECK_FILE },
  duplicate_json_key: { title: "同一对象里有重复的字段", fix: "删掉多余的一项后再打开。" },
  schema_key_mismatch: {
    title: "字段不符合格式要求",
    fix: "确认没有把素材目录和蓝图选反，再对照技术信息修正字段。",
  },
  redline_url_media: {
    title: "文件里有网址或媒体文件引用",
    fix: "PokoLoom 只接受结构化数据，删掉这些引用后再打开。",
  },
  // 素材目录
  coordinate_system_mismatch: { title: "坐标系约定不一致", fix: "用配套的目录工具重新生成。" },
  source_identity_mismatch: { title: "数据来源信息不一致", fix: "核对来源的标识、仓库和版本。" },
  license_mismatch: { title: "许可证信息不一致", fix: "条目的许可证须与它的来源相同。" },
  unknown_field_forbidden: { title: "含有未登记的扩展字段", fix: "删掉扩展字段，或先在目录规范中登记。" },
  asset_key_invalid: { title: "外观标识格式不正确", fix: "应为“命名空间:路径”，只用小写字母、数字和下划线。" },
  footprint_mismatch: { title: "占地格数与尺寸不符", fix: "占地格数应等于宽乘深。" },
  rotation_mode_mismatch: { title: "旋转方式与允许角度不符", fix: "按旋转方式改正允许角度。" },
  rotation_bounds_mismatch: { title: "旋转后的尺寸不正确", fix: "转 90° 和 270° 时宽与深应互换。" },
  permission_matrix: { title: "施工许可缺少依据", fix: "没有核验记录的物件不能标为可自动施工。" },
  cross_table_duplicate_id: { title: "标识重复", fix: "物品和可摆放物件的标识与编号都不能重复。" },
  recipe_index_mismatch: { title: "配方索引对不上", fix: "核对条目列出的配方与配方表。" },
  acquisition_recipe_mismatch: { title: "获取方式与配方不符", fix: "有配方的条目应标为可制作。" },
  // 蓝图
  invalid_header: { title: "蓝图版本或目录信息无效", fix: "当前只支持 1.0.0 版蓝图，并须写明素材目录。" },
  bounds_invalid: { title: "尺寸不能为零", fix: "宽、高、深都至少为 1 格。" },
  bounds_overflow: { title: "坐标超出可表示的范围", fix: "减小起点或尺寸。" },
  anchor_out_of_bounds: { title: "定位点在蓝图范围外", fix: "把定位点移到蓝图范围内。" },
  out_of_bounds: { title: "超出蓝图范围", fix: "移动或缩小它，或扩大蓝图范围。" },
  geometry_conflict: { title: "两处占用同一格", fix: "移开其中一处，另一处的编号见技术信息。" },
  placeable_missing: { title: "素材目录里没有这个物件", fix: "改用目录中的物件，或换用包含它的目录。" },
  fill_requires_unit_placeable: { title: "填充只能用 1×1×1 的方块", fix: "较大的物件须逐个摆放。" },
  rotation_not_allowed: { title: "这个物件不能转到该角度", fix: "改用目录允许的角度。" },
  invalid_uid: { title: "物件编号无效或重复", fix: "编号须唯一，只用字母、数字、点、下划线和连字符。" },
  support_reference_invalid: { title: "依附的物件不存在", fix: "应指向同一蓝图里的另一个物件。" },
  paint_part_invalid: { title: "涂装部位无效或重复", fix: "部位从 1 开始，每个部位只写一次。" },
  paint_empty: { title: "涂装没有颜色或图案", fix: "至少填写一项，或删掉这条涂装。" },
  paint_color_invalid: { title: "颜色格式不正确", fix: "使用 #RRGGBB，例如 #266C68。" },
  paint_pattern_invalid: { title: "图案名称为空", fix: "填写图案，或删掉这一项。" },
  paint_slot_invalid: { title: "该部位不能这样涂装", fix: "改用目录开放的部位。" },
  zone_conflict: { title: "保留区与须为空区相交", fix: "调整其中一个区域。" },
  keep_overlap: { title: "计划占用了保留区", fix: "移开物件，或缩小保留区。" },
  must_be_empty_overlap: { title: "计划占用了须为空的区域", fix: "移开物件，或缩小该区域。" },
};

const LIMITS: Record<string, string> = {
  empty_blueprint: "蓝图里没有要摆放的内容",
  catalog_ref_mismatch: "蓝图与当前素材目录不匹配",
  invalid_blueprint: "蓝图有校验错误",
  unverified_extension: "用到了依附、支撑或微调，尚未核实",
  rotation_unverified: "部分物件的可用角度尚未核实",
  auto_build_disabled: "部分物件未开放自动施工",
  multi_part_set: "含有多件套组",
  install_type_unsupported: "部分物件的安装方式不支持自动施工",
  verification_insufficient: "部分物件缺少实机核验",
};

export const ISSUE_CODES = Object.keys(ISSUES);
export const LIMIT_CODES = Object.keys(LIMITS);

const LEVELS: Record<string, string> = {
  hardware_auto_build: "数据达到自动施工的门槛，施工前仍需核对现场。",
  offline_sample: "只供离线测试，不能用于实机施工。",
  view_only: "只能查看和核算材料，不能自动施工。",
};

const ACQUISITION: Record<string, string> = {
  craftable: "可制作",
  base_material: "基础材料",
  external_or_unmapped: "来源待补",
};

const VERIFICATION: Record<string, string> = {
  hardware_l4: "实机核验",
  sample_declared: "样本声明",
  upstream_static: "静态数据",
  unverified: "未核验",
};

const lookup = <T,>(table: Record<string, T>, key: string): T | undefined =>
  Object.hasOwn(table, key) ? table[key] : undefined;

export const issueMessage = (code: string): Message =>
  lookup(ISSUES, code) ?? { title: `未收录的问题（${code}）`, fix: "查看技术信息，并在反馈时附上它。" };
export const limitMessage = (code: string): string => lookup(LIMITS, code) ?? `未收录的限制（${code}）`;
export const levelMessage = (level: string): string => lookup(LEVELS, level) ?? LEVELS.view_only!;
export const acquisitionLabel = (status: string): string => lookup(ACQUISITION, status) ?? status;
export const verificationLabel = (level: string): string => lookup(VERIFICATION, level) ?? level;

/** `fills[0].paint[1]` → `填充 1，涂装 2`。认不出的部分原样保留。 */
export function pathLabel(path: string): string {
  if (path === "$") return "整个文件";
  if (path === "anchor") return "定位点";
  if (path === "bounds") return "蓝图范围";
  const paint = /\.paint\[(\d+)\]$/.exec(path);
  const owner = paint ? path.slice(0, paint.index) : path;
  const suffix = paint ? `，涂装 ${Number(paint[1]) + 1}` : "";
  const match = /^(fills|entities|zones)\[(\d+)\](?:\((.*?)\))?/.exec(owner);
  if (!match) return path;
  const [, table, index, uid] = match;
  const order = Number(index) + 1;
  if (table === "entities") return `物件 ${uid || order}${suffix}`;
  return `${table === "fills" ? "填充" : "区域"} ${order}${suffix}`;
}
