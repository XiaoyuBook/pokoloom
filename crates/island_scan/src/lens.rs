//! 高空镜头：只有焦距、俯角、离地高度三个量，朝向固定，不偏航也不侧倾。
//!
//! 画面坐标一律按 1920×1080 计；地面坐标 x 向右、z 朝远处，一格为 1。

/// 画面中心。
pub const CENTER: (f64, f64) = (960.0, 540.0);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lens {
    /// 焦距，像素。
    pub focal: f64,
    /// 俯角，弧度。
    pub pitch: f64,
    /// 镜头高出基准地面多少格。
    pub height: f64,
    /// 镜头绕竖直轴偏了多少弧度：画面的“前”不正对南，而是偏了这么多。
    /// 实拍量到过约 0.03（不到 2 度）：每往南走两格，画面除了纵向移动还横移 8 像素。
    pub yaw: f64,
}

impl Lens {
    /// 比镜头低 `down` 格的平面上一点在画面上的位置；`(x, z)` 是相对镜头的水平位置。
    /// 落在镜头背后或太近时返回 `None`。
    pub fn project(&self, x: f64, z: f64, down: f64) -> Option<(f64, f64)> {
        self.projector()(x, z, down)
    }

    /// 同 [`project`](Self::project)，但朝向的正弦余弦只算一次：同一张照片上要投很多点时用。
    pub fn projector(&self) -> impl Fn(f64, f64, f64) -> Option<(f64, f64)> {
        let (ys, yc) = self.yaw.sin_cos();
        let (s, c) = self.pitch.sin_cos();
        let focal = self.focal;
        move |x, z, down| {
            let (x, z) = (x * yc - z * ys, x * ys + z * yc);
            let depth = z * c + down * s;
            (depth > 0.5).then(|| {
                (
                    x / depth * focal + CENTER.0,
                    (down * c - z * s) / depth * focal + CENTER.1,
                )
            })
        }
    }

    /// 画面上一点沿视线落到比镜头低 `down` 格的平面上，相对镜头的水平位置。
    /// 视线不朝下时返回 `None`。
    pub fn land(&self, u: f64, v: f64, down: f64) -> Option<(f64, f64)> {
        self.lander()(u, v, down)
    }

    /// 同 [`land`](Self::land)，但朝向的正弦余弦只算一次：同一张照片上要投很多点时用。
    pub fn lander(&self) -> impl Fn(f64, f64, f64) -> Option<(f64, f64)> {
        let ray = self.caster();
        move |u, v, down| {
            let [x, up, z] = ray(u, v);
            (up < -0.05).then(|| (x * down / -up, z * down / -up))
        }
    }

    /// 画面上一点的视线方向：右、上、前。
    pub fn ray(&self, u: f64, v: f64) -> [f64; 3] {
        self.caster()(u, v)
    }

    fn caster(&self) -> impl Fn(f64, f64) -> [f64; 3] + use<> {
        let (s, c) = self.pitch.sin_cos();
        let (ys, yc) = self.yaw.sin_cos();
        let focal = self.focal;
        move |u, v| {
            let (x, y) = ((u - CENTER.0) / focal, (v - CENTER.1) / focal);
            let z = c - y * s;
            [x * yc + z * ys, -(s + y * c), z * yc - x * ys]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn land_undoes_project() {
        let lens = Lens {
            focal: 1300.0,
            pitch: 0.76,
            height: 9.0,
            yaw: 0.03,
        };
        for (x, z, down) in [(0.0, 5.0, 9.0), (-3.5, 11.0, 8.0), (4.0, 1.5, 10.0)] {
            let (u, v) = lens.project(x, z, down).unwrap();
            let (a, b) = lens.land(u, v, down).unwrap();
            assert!((a - x).abs() < 1e-9 && (b - z).abs() < 1e-9);
        }
        assert!(lens.project(0.0, -20.0, 9.0).is_none());
        assert!(lens.land(960.0, -3000.0, 9.0).is_none());
    }
}
