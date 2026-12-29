//! 读数与场地文件之间的换算和对照。场地文件格式见 `packages/island-editor/README.md`。

use crate::{
    photo::Kind,
    read::{Reading, Trust},
};
use serde::Deserialize;

/// 场地文件里与对照有关的部分。
#[derive(Deserialize)]
pub struct Site {
    pub origin: Origin,
    /// 第一行最远。
    pub height: Vec<String>,
    pub surface: Vec<String>,
}

#[derive(Deserialize)]
pub struct Origin {
    pub x: i32,
    pub z: i32,
}

impl Site {
    pub fn parse(text: &str) -> Result<Self, String> {
        let site: Self = serde_json::from_str(text).map_err(|e| format!("场地文件无效：{e}"))?;
        let width = site.height.first().map_or(0, String::len);
        let even = |rows: &[String]| {
            rows.len() == site.height.len() && rows.iter().all(|r| r.len() == width)
        };
        if width == 0 || !even(&site.height) || !even(&site.surface) {
            return Err("场地文件无效：各行长度不一致".into());
        }
        Ok(site)
    }

    /// 某格的高度和地表；没看清或在范围外返回 `None`。
    pub fn at(&self, x: i32, z: i32) -> Option<(i32, bool)> {
        let depth = self.height.len() as i32;
        let (i, j) = (x - self.origin.x, depth - 1 - (z - self.origin.z));
        if i < 0 || j < 0 || j >= depth {
            return None;
        }
        let h = *self.height[j as usize].as_bytes().get(i as usize)?;
        let s = *self.surface[j as usize].as_bytes().get(i as usize)?;
        h.is_ascii_digit().then(|| (i32::from(h - b'0'), s == b'p'))
    }

    pub fn cells(&self) -> impl Iterator<Item = (i32, i32)> + use<'_> {
        let (w, d) = (self.height[0].len() as i32, self.height.len() as i32);
        (0..d).flat_map(move |j| (0..w).map(move |i| (self.origin.x + i, self.origin.z + j)))
    }
}

/// 一处不一致。
#[derive(Debug, PartialEq)]
pub struct Clash {
    pub cell: (i32, i32),
    pub trust: Trust,
    /// 场地文件里的高度和是否泥路。
    pub theirs: (i32, bool),
    /// 读数换算到同一基准后的高度和是否泥路。
    pub ours: (i32, bool),
}

/// 对照结果。
#[derive(Debug, Default)]
pub struct Tally {
    /// 场地文件里有读数的格数。
    pub theirs: usize,
    /// 双方都有读数的格数。
    pub both: usize,
    pub clashes: Vec<Clash>,
    /// 双方都有读数的格里，各种可靠程度各有几格。
    pub seen: usize,
    pub guess: usize,
}

impl Tally {
    pub fn agreed(&self) -> usize {
        self.both - self.clashes.len()
    }
}

/// `base` 是读数里的基准地面在场地文件里的高度。
pub fn compare(site: &Site, reading: &Reading, base: i32) -> Tally {
    let mut tally = Tally::default();
    for (x, z) in site.cells() {
        let Some(theirs) = site.at(x, z) else {
            continue;
        };
        tally.theirs += 1;
        let Some(column) = reading.at(x, z) else {
            continue;
        };
        tally.both += 1;
        match column.trust {
            Trust::Seen => tally.seen += 1,
            Trust::Guess => tally.guess += 1,
        }
        let ours = (column.height + base, column.mud());
        if ours != theirs {
            tally.clashes.push(Clash {
                cell: (x, z),
                trust: column.trust,
                theirs,
                ours,
            });
        }
    }
    tally
}

/// 把读数写成俯视的字符行，第一行最远：高度行和地表行。没看到的格写 `?`。
/// 高度 0 到 9 写数字，10 以上写 `+`，0 以下写 `-`。
/// 地表：`g` 草、`p` 泥路、`s` 石或土、`w` 水、`o` 其他。
pub fn rows(reading: &Reading, base: i32) -> (Vec<String>, Vec<String>) {
    let area = &reading.area;
    let mut height = vec![];
    let mut surface = vec![];
    for j in (0..area.depth as i32).rev() {
        let (mut h, mut s) = (String::new(), String::new());
        for i in 0..area.width as i32 {
            match reading.at(area.x0 + i, area.z0 + j) {
                Some(c) => {
                    h.push(match c.height + base {
                        level @ 0..=9 => char::from(b'0' + level as u8),
                        level if level > 9 => '+',
                        _ => '-',
                    });
                    s.push(match c.kind {
                        Kind::Grass => 'g',
                        Kind::Mud => 'p',
                        Kind::Stone => 's',
                        Kind::Water => 'w',
                        Kind::Sand => 'a',
                        Kind::Other => 'o',
                    });
                }
                None => {
                    h.push('?');
                    s.push('?');
                }
            }
        }
        height.push(h);
        surface.push(s);
    }
    (height, surface)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        fit::Area,
        read::{Column, Reading},
    };

    const TEXT: &str = r#"{"origin":{"x":-1,"z":2},"height":["4?5","344"],"surface":["g?g","gpp"],"name":"别的字段不管"}"#;

    fn reading(columns: Vec<Option<Column>>) -> Reading {
        Reading {
            area: Area {
                x0: -1,
                z0: 2,
                width: 3,
                depth: 2,
            },
            columns,
            sound: true,
            looked: 0,
            clear: 0,
        }
    }

    #[test]
    fn first_row_is_the_far_one() {
        let site = Site::parse(TEXT).unwrap();
        assert_eq!(site.at(-1, 2), Some((3, false)));
        assert_eq!(site.at(0, 2), Some((4, true)));
        assert_eq!(site.at(1, 3), Some((5, false)));
        assert_eq!(site.at(0, 3), None);
        assert_eq!(site.at(2, 2), None);
        assert_eq!(site.at(-1, 4), None);
        assert!(
            Site::parse(r#"{"origin":{"x":0,"z":0},"height":["44","4"],"surface":["gg","g"]}"#)
                .is_err()
        );
    }

    #[test]
    fn clashes_are_listed_cell_by_cell() {
        let site = Site::parse(TEXT).unwrap();
        let seen = |height, mud| {
            Some(Column {
                height,
                kind: if mud { Kind::Mud } else { Kind::Grass },
                trust: Trust::Seen,
            })
        };
        // 从近到远：近行 3草 4泥 4泥，远行 4草 ? 5草。
        let ours = reading(vec![
            seen(-1, false),
            seen(0, true),
            seen(0, false),
            None,
            seen(0, false),
            Some(Column {
                height: 0,
                kind: Kind::Stone,
                trust: Trust::Guess,
            }),
        ]);
        let tally = compare(&site, &ours, 4);
        assert_eq!((tally.theirs, tally.both, tally.agreed()), (5, 4, 2));
        assert_eq!((tally.seen, tally.guess), (3, 1));
        assert_eq!(
            tally.clashes,
            vec![
                Clash {
                    cell: (1, 2),
                    trust: Trust::Seen,
                    theirs: (4, true),
                    ours: (4, false)
                },
                Clash {
                    cell: (1, 3),
                    trust: Trust::Guess,
                    theirs: (5, false),
                    ours: (4, false)
                },
            ]
        );
        let (height, surface) = rows(&ours, 4);
        assert_eq!(height, ["?44", "344"]);
        assert_eq!(surface, ["?gs", "gpg"]);
        // 一位数字装不下的高度。
        assert_eq!(rows(&ours, 12).0, ["?++", "+++"]);
        assert_eq!(rows(&ours, 0).0, ["?00", "-00"]);
    }
}
