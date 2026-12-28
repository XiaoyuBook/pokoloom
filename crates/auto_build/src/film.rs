//! 施工录像：把采集画面写成 Motion JPEG 的 AVI，常见播放器都能直接打开。

use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use std::io::{self, Seek, SeekFrom, Write};
use vision_ops::pixel::RgbaImage;

/// 压成一帧。色度须减半采样（4:2:0）：Windows 自带的解码器遇到 4:4:4 会把颜色读串行。
pub fn still(image: &RgbaImage) -> Option<Vec<u8>> {
    let (width, height) = (
        image.width().try_into().ok()?,
        image.height().try_into().ok()?,
    );
    let mut jpeg = Vec::new();
    let mut encoder = Encoder::new(&mut jpeg, 80);
    encoder.set_sampling_factor(SamplingFactor::F_2_2);
    encoder
        .encode(image.bytes(), width, height, ColorType::Rgba)
        .ok()?;
    Some(jpeg)
}

/// 单个文件的上限，留在各播放器都认的 2 GB 以内。
const FULL: u64 = 1_900_000_000;

/// 正在写的一段录像，帧率固定。
pub struct Film<W: Write + Seek> {
    out: W,
    size: (u32, u32),
    /// 每帧多少毫秒。
    step: u64,
    /// 首帧的采集时刻。
    began: Option<u64>,
    /// 每帧数据块在 `movi` 里的位置与长度，长度为 0 表示重复上一帧。
    index: Vec<(u32, u32)>,
    /// `movi` 列表已写多少字节，含开头的四个字符。
    body: u64,
}

impl<W: Write + Seek> Film<W> {
    pub fn new(mut out: W, size: (u32, u32), step: u64) -> io::Result<Self> {
        out.write_all(&head(size, step, 0, 4, 0))?;
        Ok(Self {
            out,
            size,
            step,
            began: None,
            index: Vec::new(),
            body: 4,
        })
    }

    /// 加入 `at` 毫秒时采到的一帧。按采集时刻排位：漏掉的用上一帧补，来得太密的略过。
    /// 返回是否还写得下。
    pub fn push(&mut self, at: u64, jpeg: &[u8]) -> io::Result<bool> {
        let began = *self.began.get_or_insert(at);
        let place = ((at.saturating_sub(began) + self.step / 2) / self.step) as usize;
        if place < self.index.len() {
            return Ok(true);
        }
        let need = jpeg.len() as u64 + 24 * (place - self.index.len() + 1) as u64;
        if self.body + need + 16 * self.index.len() as u64 > FULL {
            return Ok(false);
        }
        while self.index.len() < place {
            self.chunk(&[])?;
        }
        self.chunk(jpeg)?;
        Ok(true)
    }

    fn chunk(&mut self, data: &[u8]) -> io::Result<()> {
        self.index.push((self.body as u32, data.len() as u32));
        self.out.write_all(b"00dc")?;
        self.out.write_all(&(data.len() as u32).to_le_bytes())?;
        self.out.write_all(data)?;
        let pad = data.len() % 2;
        self.out.write_all(&[0][..pad])?;
        self.body += (8 + data.len() + pad) as u64;
        Ok(())
    }

    /// 写好索引，回填帧数与长度。没有收尾的文件多半打不开。
    pub fn finish(mut self) -> io::Result<W> {
        let mut tail = b"idx1".to_vec();
        tail.extend((16 * self.index.len() as u32).to_le_bytes());
        for &(at, len) in &self.index {
            tail.extend(b"00dc");
            // 只有完整的帧能从那里开始播。
            tail.extend((if len > 0 { 0x10u32 } else { 0 }).to_le_bytes());
            tail.extend(at.to_le_bytes());
            tail.extend(len.to_le_bytes());
        }
        self.out.write_all(&tail)?;
        self.out.seek(SeekFrom::Start(0))?;
        self.out.write_all(&head(
            self.size,
            self.step,
            self.index.len() as u32,
            self.body as u32,
            tail.len() as u32,
        ))?;
        self.out.flush()?;
        Ok(self.out)
    }
}

/// 文件开头直到 `movi` 四个字符之前。长度固定，因此可以先占位再回填。
fn head((width, height): (u32, u32), step: u64, frames: u32, body: u32, tail: u32) -> Vec<u8> {
    let words = |v: &[u32]| v.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
    let list = |kind: &[u8; 4], data: &[u8]| {
        [b"LIST", &words(&[data.len() as u32 + 4])[..], kind, data].concat()
    };
    let part =
        |kind: &[u8; 4], data: &[u8]| [kind, &words(&[data.len() as u32])[..], data].concat();
    let main = words(&[
        step as u32 * 1000,
        0,
        0,
        0x10, // 带索引
        frames,
        0,
        1,
        0,
        width,
        height,
        0,
        0,
        0,
        0,
    ]);
    let stream = [
        &b"vidsMJPG"[..],
        &words(&[0, 0, 0, step as u32, 1000, 0, frames, 0, u32::MAX, 0, 0]),
        &words(&[width | height << 16]),
    ]
    .concat();
    let format = [
        &words(&[40, width, height, 1 | 24 << 16])[..],
        b"MJPG",
        &words(&[width * height * 3, 0, 0, 0, 0]),
    ]
    .concat();
    let info = list(
        b"strl",
        &[part(b"strh", &stream), part(b"strf", &format)].concat(),
    );
    let info = list(b"hdrl", &[part(b"avih", &main), info].concat());
    let total = 4 + info.len() as u32 + 8 + body + tail;
    [
        &b"RIFF"[..],
        &words(&[total]),
        b"AVI ",
        &info,
        b"LIST",
        &words(&[body]),
        b"movi",
    ]
    .concat()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn word(file: &[u8], at: usize) -> usize {
        u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize
    }

    #[test]
    fn colour_is_stored_the_way_players_expect() {
        let image = RgbaImage::new(32, 16, [40, 90, 200, 255].repeat(32 * 16)).unwrap();
        let jpeg = still(&image).unwrap();
        // 帧头里依次是：标记、长度、位深、高、宽、分量数，再是各分量的编号、采样、量化表。
        let head = jpeg.windows(2).position(|w| w == [0xff, 0xc0]).unwrap();
        let sampling = [11, 14, 17].map(|i| jpeg[head + i]);
        assert_eq!(sampling, [0x22, 0x11, 0x11]);
        let back = vision_ops::pixel::decode_image(&jpeg).unwrap();
        for (got, want) in back.bytes()[..3].iter().zip([40u8, 90, 200]) {
            assert!(got.abs_diff(want) < 6, "{got} {want}");
        }
    }

    #[test]
    fn frames_keep_their_moments_and_the_index_finds_them() {
        let mut film = Film::new(Cursor::new(Vec::new()), (4, 2), 100).unwrap();
        // 300 毫秒处漏了一帧，505 与 500 挤在同一格。
        for (at, data) in [
            (1000, &b"abc"[..]),
            (1098, b"de"),
            (1203, b"f"),
            (1400, b"gh"),
            (1405, b"xx"),
        ] {
            assert!(film.push(at, data).unwrap());
        }
        let file = film.finish().unwrap().into_inner();
        assert_eq!(word(&file, 4) + 8, file.len());
        let movi = file.windows(4).position(|w| w == b"movi").unwrap();
        let tail = movi + word(&file, movi - 4);
        assert_eq!(&file[tail..tail + 4], b"idx1");
        assert_eq!(word(&file, tail + 4), 16 * 5);
        let frames: Vec<_> = (0..5)
            .map(|i| {
                let entry = tail + 8 + 16 * i;
                let at = movi + word(&file, entry + 8);
                let len = word(&file, entry + 12);
                assert_eq!(&file[at..at + 4], b"00dc");
                assert_eq!(word(&file, at + 4), len);
                &file[at + 8..at + 8 + len]
            })
            .collect();
        assert_eq!(frames, [&b"abc"[..], b"de", b"f", b"", b"gh"]);
        let main = file.windows(4).position(|w| w == b"avih").unwrap() + 8;
        assert_eq!(word(&file, main + 16), 5);
    }
}
