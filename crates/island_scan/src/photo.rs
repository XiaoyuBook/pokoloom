//! 一张高空照片，以及从颜色认泥路、认角色的规则。

use crate::lens::CENTER;
use std::path::Path;

/// 照片。取色坐标按 1920×1080 计，实际分辨率可以不同。
#[derive(Clone)]
pub struct Photo {
    width: usize,
    height: usize,
    rgb: Vec<u8>,
    /// 实际像素与 1920 宽的比。
    scale: f64,
}

/// 泥路：偏橙偏黄的亮色。门槛按采集卡默认颜色、白天光线（晴、多云、雨）标定。
pub fn is_mud([r, g, b]: [u8; 3]) -> bool {
    // 强光下红已经顶到头，绿跟上来，只剩“红不比绿少、蓝明显少”这一条还成立。
    r > 205
        && g > 165
        && b > 95
        && b < 215
        && u16::from(r) + 2 >= u16::from(g)
        && u16::from(r) > u16::from(b) + 50
}

/// 草：绿得明显。按比例而不按差值，阴影里的草也算。
pub fn is_grass([r, g, b]: [f32; 3]) -> bool {
    g > 60.0 && g > r * 1.15 && g > b * 1.25
}

/// 地表种类。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Grass,
    Mud,
    /// 石面、石壁、土面：发灰，没什么颜色。
    Stone,
    Water,
    /// 沙滩：很浅的米黄，比泥路浅得多。
    Sand,
    /// 摆设、宝可梦、植物，或者认不出的。
    Other,
}

impl Kind {
    pub const ALL: [Kind; 6] = [
        Kind::Grass,
        Kind::Mud,
        Kind::Stone,
        Kind::Water,
        Kind::Sand,
        Kind::Other,
    ];
}

/// 一个像素的颜色像哪种地表。门槛按采集卡默认颜色、白天光线标定。
pub fn kind(c: [f32; 3]) -> Kind {
    let [r, g, b] = c;
    let (high, low) = (r.max(g).max(b), r.min(g).min(b));
    if r > 238.0 && g > 220.0 && b > 172.0 && b < 205.0 && r - b < 80.0 {
        // 实拍沙滩约 (250, 232, 188)；泥路约 (225, 176, 110)，绿和蓝都低得多。
        Kind::Sand
    } else if is_mud(c.map(|v| v as u8)) {
        Kind::Mud
    } else if g > 140.0 && b > 140.0 && r < g * 0.62 && (g - b).abs() < 45.0 {
        Kind::Water
    } else if is_grass(c) && r > g * 0.45 {
        // 草地偏黄绿；灌木、树叶偏深绿偏蓝，不算。
        Kind::Grass
    } else if high - low < 60.0 && high > 70.0 {
        Kind::Stone
    } else {
        Kind::Other
    }
}

/// 角色身体：发白而略偏蓝紫。白栅栏之类也会中，要靠位置和大小再挑。
fn is_body([r, g, b]: [u8; 3]) -> bool {
    b > 205 && r > 175 && g > 175 && u16::from(b) + 6 >= u16::from(r).max(u16::from(g))
}

/// 浅而不鲜艳：草、泥路、水都比这鲜艳，角色身体在阴天、雨天也满足。石头也会中。
fn is_pale([r, g, b]: [u8; 3]) -> bool {
    let (low, high) = (r.min(g).min(b), r.max(g).max(b));
    low > 140 && high - low < 60
}

impl Photo {
    /// `rgb` 每像素三字节，逐行排列。
    pub fn new(width: usize, height: usize, rgb: Vec<u8>) -> Result<Self, String> {
        if width == 0 || height == 0 || rgb.len() != width * height * 3 {
            return Err("照片大小与数据不符".into());
        }
        Ok(Self {
            width,
            height,
            rgb,
            scale: width as f64 / (CENTER.0 * 2.0),
        })
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("读不到照片：{e}"))?;
        let image =
            vision_ops::pixel::decode_image(&bytes).map_err(|e| format!("照片解不开：{e}"))?;
        let rgb = image
            .bytes()
            .chunks_exact(4)
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        Self::new(image.width() as usize, image.height() as usize, rgb)
    }

    /// 画面外返回 `None`。
    pub fn rgb(&self, u: f64, v: f64) -> Option<[u8; 3]> {
        let (x, y) = ((u * self.scale).floor(), (v * self.scale).floor());
        if x < 0.0 || y < 0.0 || x >= self.width as f64 || y >= self.height as f64 {
            return None;
        }
        let at = (y as usize * self.width + x as usize) * 3;
        Some([self.rgb[at], self.rgb[at + 1], self.rgb[at + 2]])
    }

    /// 周围五点的平均色，抹掉压缩噪点。
    pub fn soft(&self, u: f64, v: f64) -> Option<[f32; 3]> {
        let mut sum = [0f32; 3];
        for (a, b) in [(0.0, 0.0), (3.0, 0.0), (0.0, 3.0), (-3.0, 0.0), (0.0, -3.0)] {
            let p = self.rgb(u + a, v + b)?;
            for k in 0..3 {
                sum[k] += f32::from(p[k]) / 5.0;
            }
        }
        Some(sum)
    }

    /// 角色身体在画面上的中心。镜头总是大致对着角色，因此只在画面中部找。
    pub fn body(&self) -> Option<(f64, f64)> {
        let reaches = [330.0, 200.0, 130.0, 110.0, 110.0];
        let start = (CENTER.0, CENTER.1 + 80.0);
        // 雨天从正上方看，身体发粉发灰，够不上平时的颜色；找不到时放宽成“浅而不鲜艳”再找一次。
        self.body_from(start, &reaches, is_body)
            .or_else(|| self.body_from(start, &reaches, is_pale))
    }

    /// 只在 `near` 附近找角色身体。
    pub fn body_near(&self, near: (f64, f64)) -> Option<(f64, f64)> {
        self.body_from(near, &[85.0; 6], is_body)
            .or_else(|| self.body_from(near, &[85.0; 6], is_pale))
    }

    fn body_from(
        &self,
        start: (f64, f64),
        reaches: &[f64],
        test: fn([u8; 3]) -> bool,
    ) -> Option<(f64, f64)> {
        let mut at = start;
        let mut found = None;
        for &reach in reaches {
            let (mut su, mut sv, mut n) = (0.0, 0.0, 0.0);
            let mut v = at.1 - reach;
            while v <= at.1 + reach {
                let mut u = at.0 - reach;
                while u <= at.0 + reach {
                    if !covered(u, v, None) && self.rgb(u, v).is_some_and(test) {
                        su += u;
                        sv += v;
                        n += 1.0;
                    }
                    u += 4.0;
                }
                v += 4.0;
            }
            // 身体约 150 像素宽，按 4 像素取样至少有几百点。
            if n < 120.0 {
                return found;
            }
            at = (su / n, sv / n);
            found = Some(at);
        }
        found
    }
}

/// 画面上不是地面的部分：随身栏、能力盘、按键提示，以及角色和手里方块的预览。
pub fn covered(u: f64, v: f64, body: Option<(f64, f64)>) -> bool {
    // 随身栏、能力盘、最下面一行按键提示。
    let hud = (u > 370.0 && u < 1540.0 && v > 855.0 && v < 1010.0)
        || (u > 1530.0 && v > 815.0)
        || (u > 590.0 && u < 1320.0 && v >= 1010.0);
    let actor =
        body.is_some_and(|(bu, bv)| (u - bu).abs() < 165.0 && v > bv - 245.0 && v < bv + 85.0);
    hud || actor || !(6.0..1914.0).contains(&u) || !(6.0..1074.0).contains(&v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        assert!(is_mud([240, 205, 150]));
        assert!(!is_mud([90, 190, 60]));
        assert!(!is_mud([235, 232, 250]));
        assert!(is_body([235, 232, 250]));
        assert!(!is_body([240, 205, 150]));
    }

    #[test]
    fn finds_the_body_near_the_middle() {
        let (w, h) = (480usize, 270usize);
        let mut rgb = vec![80u8; w * h * 3];
        for y in 150..180 {
            for x in 225..265 {
                rgb[(y * w + x) * 3..][..3].copy_from_slice(&[235, 232, 250]);
            }
        }
        let photo = Photo::new(w, h, rgb).unwrap();
        let (u, v) = photo.body().unwrap();
        assert!(
            (u - 980.0).abs() < 8.0 && (v - 660.0).abs() < 8.0,
            "{u} {v}"
        );
        assert!(
            Photo::new(w, h, vec![80u8; w * h * 3])
                .unwrap()
                .body()
                .is_none()
        );
        assert!(covered(960.0, 900.0, None) && !covered(300.0, 300.0, Some((960.0, 620.0))));
    }
}
