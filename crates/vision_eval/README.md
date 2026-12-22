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
