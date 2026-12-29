# vision_eval (`pokoloom-vision`)

面向 PokoLoom `#15` / `#11` 的无头采集录制、本地模板标定与逐帧流式离线感知评估工具。

## 合规红线

- 实机录制包（`recordings/`、`captures/`）、本地标定模板（`local-assets/`、`calibrations/`）与评估输出（`eval-outputs/`）**仅保存于本机忽略目录，严禁提交至仓库或随程序分发**。
- 仓内全部单元测试与属性测试仅使用程序生成的合成图像。

## 快速用法

```powershell
# 1. 列出本机 Windows 采集卡（MSMF / DirectShow）与 OBS 窗口（WGC）
cargo run -p vision_eval -- devices

# 2. 录制受控实机原始流并交互式标注动作时刻（m=Move, p=Place, c=CameraShift, q=停止；拒绝覆盖已有目录）
cargo run -p vision_eval -- record --out recordings/sess1 --backend msmf --session-id sess1 --route gamepad --partition holdout --tier must-pass

# 3. 从本地单帧裁取局部标定模板至本地忽略目录
cargo run -p vision_eval -- calibrate --out calibrations/gamepad --recording recordings/sess1 --frame-seq 1 --search-roi ... --locator-crop ... --build-mode-crop ... --material-crop ... --anchor-crop ... --dialog-roi ... --empty-cell-crop ... --occlusion-watch-roi ...

# 4. 逐帧流式离线评估与冻结注入回放（恒定 O(1) 内存，不走 SyntheticSource；可选流式输出事件明细 JSONL）
cargo run -p vision_eval -- eval --recording recordings/sess1 --recording recordings/sess2 --calibration calibrations/gamepad/calibration.json --freeze-after-action 2:0:300 --events-out eval-outputs/events.jsonl --out eval-outputs/report.json
```

## 动作与画面

`vision_core::observer` 仅输出画面事实；`vision_core::gate` 按事实、动作与显式时间裁决。回放按时间先投递动作再处理同毫秒的帧。每段动作 ID 从正整数严格递增，时间不回退。每个已接收动作只结算一次，见报告 `settlements` 的按原因计数。帧字段 `post_place` 只作显示，不可重复记账。EOF 先中止在途动作，尾部动作另计为未观测。

位移没有动作 ID。重叠/缺基线的移动以及 `CameraShift`、`Custom` 等可能改变画面的非放置动作，均须等最晚响应截止时刻过去，再重采基线、独立移动并重新稳定。无响应锁存冻结；任何未能确认的放置另锁待复核，换代、等待和移动都不能解锁。仅在旧动作已过截止期或已确认输入中立、明确开始独立片段时调用 `reset_segment()`；离线评估器不会自动重置，放置失败后请结束本次录制并另开新录制。这里的离线窗口不代替 #11 对人工标注误差和实机响应时延的核验。

## 标定检查

`calibrate` 优先使用 `--locator-mask <PNG>`（与定位模板同尺寸，灰度非零为前景），否则取有效 alpha（≥128）。不透明手柄选框仅在空格裁区严格内含时自动去掉内区；鼠标指针请提供遮罩或带有效 alpha 的模板。全前景、全背景或错尺寸遮罩不能生成标定。默认材料阈值为 0.90。锚点外扩 3 px，容差 2 px，容差外并列峰也视作视角不可信，请选择独特纹理。所有模板须能放入各自 ROI，邻格不得与目标相交。当前格没有任何画面内邻格时拒放。

## 如何读评估结果

显式标签或标定加载失败、动作文件缺失、路线或画面尺寸不符会报错。空动作文件合法。多个录制目录不能共用一个 `--labels`，请分别提供 `labels.jsonl`。未标定、缺默认标签、没有已评估事件、丢帧、采集残帧、零观测事件、未命中冻结窗或 EOF 未决/尾部动作会保留诊断报告，标为 `valid=false` 并非零退出，不能作为路线验收通过依据。

带 `expected_cursor` 的已观测事件按窗计数：整窗未定位计 `localization_missed`；至少一次定位才计 `localization_evaluated`，其中任一次超差计一次 `localization_errors`。零观测仍归 `unevaluated_events`。

## 录制收尾

定时与交互录制均处理 Ctrl+C 以及 Windows 下的关闭窗口事件：收到信号后会停止采集并正常排空落盘（关闭窗口路径的收尾与清单重试设有上限以适配系统时限）。注销、关机不保证收尾，请先停止录制。定时录制每 50 ms 检查采集与写盘故障。停止前不是 Live、断流、写盘失败或零帧都以非零退出，并在可写时记录 Failed。清单替换失败保留初始非完成状态并报错。使用库时，先停止采集，再释放挂载守卫与所有 tap，最后调用 `finish()?` 并检查 `stats.last_error`。背压丢帧仍会告警，不能用于有效评估。采集残帧同样告警并写入清单的 `incomplete_frames`，不能用于有效评估；`unverified_frames` 表示无法确认是否完整的帧数，只提示，不影响 `valid`；`mjpg_header_and_end_marker_only_frames` 表示录制时只检查了文件头和结束标记的 MJPG 帧数，扫描数据要到读取像素或离线严格解码时才校验，评估读到中间丢数据的帧会直接报错。旧录像没有前两项时按“未检查”提示。
