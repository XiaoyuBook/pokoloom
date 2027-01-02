//! 一格的读数、状态与测量日期。
use std::fmt;

/// 地表种类。只分得出这几类；认不出归到 `Other`，不猜。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Surface {
    Grass,
    Path,
    Water,
    Sand,
    Rock,
    Other,
}

impl Surface {
    pub const ALL: [Self; 6] = [
        Self::Grass,
        Self::Path,
        Self::Water,
        Self::Sand,
        Self::Rock,
        Self::Other,
    ];

    /// 文件里的一个字。
    pub fn letter(self) -> char {
        match self {
            Self::Grass => 'g',
            Self::Path => 'p',
            Self::Water => 'w',
            Self::Sand => 's',
            Self::Rock => 'r',
            Self::Other => 'o',
        }
    }

    pub fn from_letter(c: char) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.letter() == c)
    }
}

/// 看清的一格：地面高度、地表、是否被占用，三项齐全才算读数。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Reading {
    /// 地面高度，宝可梦中心地面为 0。
    pub height: i16,
    pub surface: Surface,
    /// 地面上有东西占着；不区分是什么。
    pub occupied: bool,
}

/// 测量日期（现实日期，不是主机日期），`YYYY-MM-DD`。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Date {
    year: u16,
    month: u8,
    day: u8,
}

impl Date {
    pub fn new(year: u16, month: u8, day: u8) -> Option<Self> {
        let leap =
            year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
        let days = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => return None,
        };
        ((1..=9999).contains(&year) && (1..=days).contains(&day)).then_some(Self {
            year,
            month,
            day,
        })
    }

    pub fn parse(text: &str) -> Option<Self> {
        let b = text.as_bytes();
        if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
            return None;
        }
        let num = |s: &str| {
            s.bytes()
                .all(|c| c.is_ascii_digit())
                .then(|| s.parse::<u16>().ok())
                .flatten()
        };
        let (y, m, d) = (num(&text[..4])?, num(&text[5..7])?, num(&text[8..])?);
        Self::new(y, u8::try_from(m).ok()?, u8::try_from(d).ok()?)
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

impl serde::Serialize for Date {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}
impl<'de> serde::Deserialize<'de> for Date {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = <String as serde::Deserialize>::deserialize(deserializer)?;
        Self::parse(&text).ok_or_else(|| serde::de::Error::custom("日期应写作 YYYY-MM-DD"))
    }
}

/// 一次观测对一格的结论。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sight {
    /// 看了，但没看清（被挡住、太远、读数不稳）。
    Unclear,
    Clear(Reading),
}

/// 模型里的一格。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Cell {
    /// 从没扫到过。
    #[default]
    Unseen,
    /// 扫到过，但没看清；不猜它是什么。
    Unclear { date: Date },
    /// 看清了。`manual` 表示人工改正过，扫描不再改它。
    Seen {
        reading: Reading,
        date: Date,
        manual: bool,
    },
    /// 前后矛盾：`kept` 是先有的读数，`seen` 是与它不符的最近一次读数。等人来定。
    Conflict {
        kept: Reading,
        kept_date: Date,
        seen: Reading,
        seen_date: Date,
    },
}

/// 对外只分三种状态。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Clear,
    Unknown,
    Conflict,
}

impl Cell {
    pub fn status(&self) -> Status {
        match self {
            Self::Unseen | Self::Unclear { .. } => Status::Unknown,
            Self::Seen { .. } => Status::Clear,
            Self::Conflict { .. } => Status::Conflict,
        }
    }

    /// 可以拿来用的读数：只有看清且不矛盾时才有。
    pub fn reading(&self) -> Option<Reading> {
        match self {
            Self::Seen { reading, .. } => Some(*reading),
            _ => None,
        }
    }

    pub fn is_manual(&self) -> bool {
        matches!(self, Self::Seen { manual: true, .. })
    }

    /// 最近一次测量的日期。
    pub fn date(&self) -> Option<Date> {
        match self {
            Self::Unseen => None,
            Self::Unclear { date } | Self::Seen { date, .. } => Some(*date),
            Self::Conflict {
                kept_date,
                seen_date,
                ..
            } => Some(*kept_date.max(seen_date)),
        }
    }
}
