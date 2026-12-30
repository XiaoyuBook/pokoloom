//! 把照片拉平成俯视图，供人查看拼得对不对。

use crate::{
    fit::{Area, Frame},
    lens::Lens,
};

/// 俯视图：每格 `px` 像素，远处在上，带格线。返回宽、高和 RGBA 字节。
/// 各张照片取平均，按高出基准 `level` 格的平面拉平；`mud` 为真时只画认出的泥路。
pub fn top_view(
    frames: &[Frame],
    lens: &Lens,
    eyes: &[(f64, f64)],
    area: &Area,
    px: usize,
    level: i32,
    mud: bool,
) -> (u32, u32, Vec<u8>) {
    let (w, h) = (area.width * px, area.depth * px);
    let mut out = vec![255u8; w * h * 4];
    for j in 0..h {
        for i in 0..w {
            let x = f64::from(area.x0) - 0.5 + (i as f64 + 0.5) / px as f64;
            let z = f64::from(area.z0) - 0.5 + (h - 1 - j) as f64 / px as f64 + 0.5 / px as f64;
            let (mut sum, mut n) = ([0f32; 3], 0f32);
            for (frame, eye) in frames.iter().zip(eyes) {
                let Some((u, v)) =
                    lens.project(x - eye.0, z - eye.1, lens.height - f64::from(level))
                else {
                    continue;
                };
                if !frame.open(u, v) {
                    continue;
                }
                let color = if mud {
                    frame.mud(u, v).map(|m| {
                        if m {
                            [255.0, 200.0, 60.0]
                        } else {
                            [40.0, 90.0, 40.0]
                        }
                    })
                } else {
                    frame.photo.rgb(u, v).map(|p| p.map(f32::from))
                };
                if let Some(c) = color {
                    for q in 0..3 {
                        sum[q] += c[q];
                    }
                    n += 1.0;
                }
            }
            let line = i % px == 0 || (h - 1 - j) % px == 0;
            let at = (j * w + i) * 4;
            for q in 0..3 {
                let c = if n > 0.0 { sum[q] / n } else { 20.0 };
                out[at + q] = if line { (c * 0.45) as u8 } else { c as u8 };
            }
        }
    }
    (w as u32, h as u32, out)
}
