//! 账可能记错时，用贴地画面的指纹把位置认回来：现拍的一张与附近每一格存下的指纹比，
//! 只有认得毫不含糊才改账，否则一律不认——认错比不认糟得多。
//!
//! 实机反例（2027-03-03，正南台阶）：真格 (3,14) 存下的指纹能比的格子太少、用不了，
//! 结果次像的 (3,15) 反而“领先”，账被拉到错的格上。所以附近有任何一格比不了时不认。
//! 另外镜头跟人有滞后，向南走到和向北走到同一格拍出的画面不同，方向不同的不拿来比。

/// 走到这一格时的方向。画面随它变，只有同方向的才能比。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Came {
    South,
    North,
    West,
    East,
}

/// 附近一格与现拍画面比的结果。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Match {
    /// 场地坐标。
    pub cell: (i32, i32),
    /// 存下那份指纹是从哪个方向走到时拍的；没有存过为 `None`。
    pub came: Option<Came>,
    /// 相像程度，0 到 1；能比的格子不够时为 `None`。
    pub score: Option<f32>,
}

/// 为什么不认。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refused {
    /// 附近有的格没有同方向、能比的指纹：真格可能正是它。
    Blind((i32, i32)),
    /// 最像的不够像。
    Weak,
    /// 最像的两格分不开。
    Close,
    /// 没有可比的格。
    Empty,
}

/// 最像的至少要这么像。
pub const SURE: f32 = 0.75;
/// 最像的要比次像的高出这么多。
pub const LEAD: f32 = 0.05;

/// 现拍的一张是从 `came` 方向走到的，`near` 是账上位置周围要考虑的每一格（真格必须在其中，
/// 所以范围要盖住账可能错的幅度）。认得出就给出那一格。
pub fn pick(came: Came, near: &[Match]) -> Result<(i32, i32), Refused> {
    let mut scored = Vec::with_capacity(near.len());
    for m in near {
        match (m.came, m.score) {
            (Some(c), Some(s)) if c == came => scored.push((s, m.cell)),
            _ => return Err(Refused::Blind(m.cell)),
        }
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let Some(&(best, cell)) = scored.first() else {
        return Err(Refused::Empty);
    };
    if best < SURE {
        return Err(Refused::Weak);
    }
    if scored.get(1).is_some_and(|&(next, _)| best - next < LEAD) {
        return Err(Refused::Close);
    }
    Ok(cell)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(z: i32, score: f32) -> Match {
        Match {
            cell: (3, z),
            came: Some(Came::South),
            score: Some(score),
        }
    }

    #[test]
    fn a_clear_winner_is_taken() {
        let near = [seen(11, 0.60), seen(12, 0.82), seen(13, 0.70)];
        assert_eq!(pick(Came::South, &near), Ok((3, 12)));
    }

    /// 实机反例：真格 (3,14) 的指纹比不了，(3,15) 得 0.76、(3,13) 得 0.65，旧规则认成 (3,15)。
    #[test]
    fn a_cell_that_cannot_be_compared_blocks_the_answer() {
        let blind = Match {
            cell: (3, 14),
            came: Some(Came::South),
            score: None,
        };
        let near = [seen(13, 0.65), blind, seen(15, 0.76), seen(16, 0.60)];
        assert_eq!(pick(Came::South, &near), Err(Refused::Blind((3, 14))));
    }

    #[test]
    fn a_cell_never_recorded_blocks_the_answer() {
        let never = Match {
            cell: (3, 14),
            came: None,
            score: None,
        };
        let near = [seen(13, 0.65), never, seen(15, 0.90)];
        assert_eq!(pick(Came::South, &near), Err(Refused::Blind((3, 14))));
    }

    #[test]
    fn a_print_taken_coming_the_other_way_is_not_compared() {
        let other = Match {
            cell: (3, 13),
            came: Some(Came::North),
            score: Some(0.95),
        };
        let near = [seen(12, 0.82), other];
        assert_eq!(pick(Came::South, &near), Err(Refused::Blind((3, 13))));
    }

    #[test]
    fn two_cells_that_look_alike_are_not_told_apart() {
        let near = [seen(12, 0.76), seen(13, 0.80)];
        assert_eq!(pick(Came::South, &near), Err(Refused::Close));
    }

    #[test]
    fn a_poor_best_is_not_taken() {
        let near = [seen(12, 0.50), seen(13, 0.70)];
        assert_eq!(pick(Came::South, &near), Err(Refused::Weak));
    }

    #[test]
    fn nothing_to_compare_is_refused() {
        assert_eq!(pick(Came::South, &[]), Err(Refused::Empty));
    }
}
