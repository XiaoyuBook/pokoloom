# vision_ops

`pixel::ImageView::new` 接收只读像素缓冲区与每个平面的字节偏移、步长。YUV 默认采用 BT.601 limited range，可用 `with_yuv_color` 指定采集端色彩参数。`crop_rgba` 和 `crop_gray` 返回紧密图像。`NccTemplate::find_frame` 对比当前和上一帧的灰度 ROI，重复时返回 `DuplicateFrame`。匹配位置以输入图像左上角为原点，调用方可加回 ROI 的原点换算为帧坐标。

模板匹配按成本模型在 f64 实数打包 2D FFT 互相关（两行打包、半频谱列变换并复用线程内工作缓冲）与逐块整数点积之间自动选择：FFT 路径将结果取整为精确 `u64` 整数点积并在误差上界超限时退回逐块整数点积（每块至多 65,536 个字节对），`NccTemplate` 缓存最近一次搜索尺寸的模板半频谱。积分图按灰度或 RGB 保存各通道的和及一个总平方和，去均值和归一化使用 `f64`。相同分数取从上到下、从左到右扫描时的首个位置。

## 裁剪说明

按 PokoLoom `#8` / `#15` 决策，已移除 OCR（`oar-ocr` / `ort` / DirectML）与 EasyCon `image_label` 模块，仅保留零拷贝像素算子与模板匹配底座。

## 验证

```powershell
cargo test -p vision_ops --all-features
cargo clippy -p vision_ops --all-features -- -D warnings
```
