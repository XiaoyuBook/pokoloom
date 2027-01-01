//! 程序画出的俯视场地，不含任何游戏画面。集成测试与单元测试共用，所需类型由引用处给出。

use super::{Cell, Column, HEIGHT, Shot, WIDTH};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use vision_ops::pixel::RgbaImage;

pub const SITE: &str = include_str!("../../../../examples/field_test_site.json");

/// 画面的样子。镜头数字照实机标定的抄一份，不引用被测代码，免得两边一起错。
#[derive(Clone)]
pub struct View {
    /// 角色站在哪里，可以不在整格上。
    pub at: (f32, f32),
    /// 角色中心在画面里的位置，1080p 像素。
    pub body: (f32, f32),
    pub pitch: f32,
    /// 离地几层。
    pub height: f32,
    pub blocks: BTreeSet<Cell>,
    pub path: [u8; 3],
    pub grass: [u8; 3],
    pub pouch: bool,
    /// 帽兜的颜色。
    pub hood: [u8; 3],
}

impl View {
    pub fn at(x: f32, z: f32) -> Self {
        Self {
            at: (x, z),
            body: (960.0, 520.0),
            pitch: 0.75,
            height: 0.0,
            blocks: BTreeSet::new(),
            path: [240, 210, 150],
            grass: [130, 210, 60],
            pouch: true,
            hood: [215, 185, 225],
        }
    }

    pub fn draw(&self, soil: &dyn Fn(Column) -> Option<bool>) -> Shot {
        let (focus, above, waist) = (1288.0, 3.935, 0.484);
        let (sin, cos) = self.pitch.sin_cos();
        // 画面上一点朝哪边看：右、下、深。
        let ray = |u: f32, v: f32| {
            let (a, b) = ((u - 960.0) / focus, (v - 540.0) / focus);
            [a, sin + b * cos, cos - b * sin]
        };
        // 镜头位置由角色该出现在哪里反推。
        let to = ray(self.body.0, self.body.1);
        let k = above / to[1];
        let up = above + waist + self.height;
        let eye = [self.at.0 - to[0] * k, up, self.at.1 - to[2] * k];
        let color = |u: f32, v: f32| -> [u8; 3] {
            let d = ray(u, v);
            if d[1] <= 0.01 {
                return [120, 180, 220];
            }
            let far = eye[1] / d[1];
            for i in 0..400 {
                let t = far * i as f32 / 400.0;
                let p = [eye[0] + d[0] * t, eye[1] - d[1] * t, eye[2] + d[2] * t];
                let cell = Cell {
                    x: p[0].round() as i32,
                    y: p[1].floor() as i32,
                    z: p[2].round() as i32,
                };
                if self.blocks.contains(&cell) {
                    return [200, 190, 180];
                }
            }
            let (x, z) = (eye[0] + d[0] * far, eye[2] + d[2] * far);
            match soil((x.round() as i32, z.round() as i32)) {
                Some(true) => self.path,
                Some(false) => self.grass,
                None => [140, 140, 140],
            }
        };
        let mut px = vec![255u8; (WIDTH * HEIGHT * 4) as usize];
        let mut fill = |x: u32, y: u32, n: u32, [r, g, b]: [u8; 3]| {
            for y in y..(y + n).min(HEIGHT) {
                for x in x..(x + n).min(WIDTH) {
                    let i = ((y * WIDTH + x) * 4) as usize;
                    px[i..i + 3].copy_from_slice(&[r, g, b]);
                }
            }
        };
        // 标定用的中心比整个轮廓的正中低 3.5 个缩略像素。
        let middle = self.body.1 - 28.0;
        for y in (0..HEIGHT).step_by(8) {
            for x in (0..WIDTH).step_by(8) {
                let (u, v) = (x as f32 + 4.0, y as f32 + 4.0);
                let off = ((u - self.body.0) / 60.0).hypot((v - middle) / 60.0);
                let pouch = self.pouch && (864..1000).contains(&y) && (400..1520).contains(&x);
                let tone = if pouch {
                    [245, 245, 245]
                } else if off < 1.0 {
                    // 上面是帽兜，下面是浅蓝的身子。
                    if v < middle + 16.0 {
                        self.hood
                    } else {
                        [110, 180, 235]
                    }
                } else {
                    color(u, v)
                };
                fill(x, y, 8, tone);
            }
        }
        Shot::new(RgbaImage::new(WIDTH, HEIGHT, px).unwrap()).unwrap()
    }
}

/// 直接从文件读各格是不是泥路，不经过被测的换算。
pub fn site() -> BTreeMap<Column, bool> {
    let json: Value = serde_json::from_str(SITE).unwrap();
    let rows = json["surface"].as_array().unwrap();
    let n = |k: &str| json["origin"][k].as_i64().unwrap() as i32;
    let (left, near) = (n("x"), n("z"));
    let mut out = BTreeMap::new();
    for (i, row) in rows.iter().rev().enumerate() {
        for (j, b) in row.as_str().unwrap().bytes().enumerate() {
            if b != b'?' {
                out.insert((left + j as i32, near + i as i32), b == b'p');
            }
        }
    }
    out
}
