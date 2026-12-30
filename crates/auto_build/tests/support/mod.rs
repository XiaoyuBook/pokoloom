use super::{HEIGHT, Memory, Shot, WIDTH};
use vision_ops::pixel::RgbaImage;

pub const SLOT: u32 = 3;
pub const INK: [u8; 3] = [60, 60, 60];

pub struct Canvas(Vec<u8>);

impl Canvas {
    pub fn new() -> Self {
        Self([245, 245, 245, 255].repeat((WIDTH * HEIGHT) as usize))
    }

    pub fn fill(&mut self, x: u32, y: u32, w: u32, h: u32, [r, g, b]: [u8; 3]) {
        for y in y..y + h {
            for x in x..x + w {
                let i = ((y * WIDTH + x) * 4) as usize;
                self.0[i..i + 3].copy_from_slice(&[r, g, b]);
            }
        }
    }

    /// 5×7 点阵数字，`(x, y)` 为左上角，每点占 2×3 像素，实画高度为 `t`。
    pub fn digit(&mut self, digit: u32, x: u32, y: u32, t: u32) {
        const FONT: [[u8; 7]; 10] = [
            [
                0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
            ],
            [
                0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
            ],
            [
                0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
            ],
            [
                0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
            ],
            [
                0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
            ],
            [
                0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
            ],
            [
                0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
            ],
            [
                0b11111, 0b00001, 0b00010, 0b00100, 0b00100, 0b01000, 0b01000,
            ],
            [
                0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
            ],
            [
                0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
            ],
        ];
        for (row, bits) in (0..).zip(FONT[digit as usize]) {
            for col in 0..5 {
                if bits >> (4 - col) & 1 == 1 {
                    self.fill(x + 2 * col, y + 3 * row, 2, t, INK);
                }
            }
        }
    }

    pub fn count(mut self, count: u32, shift: u32, t: u32) -> Self {
        let x = 480 + 107 * SLOT;
        if count >= 10 {
            self.digit(count / 10, x + 11 + shift, 966 + shift, t);
        }
        self.digit(count % 10, x + 29 + shift, 966 + shift, t);
        self
    }

    pub fn shot(self) -> Shot {
        Shot::new(RgbaImage::new(WIDTH, HEIGHT, self.0).unwrap()).unwrap()
    }
}

pub fn taught() -> Memory {
    let mut memory = Memory::default();
    for n in [10, 23, 45, 67, 89] {
        let shot = Canvas::new().count(n, 0, 3).shot();
        assert!(memory.teach(&shot.count_glyphs(SLOT), n), "学习 {n}");
    }
    memory
}
