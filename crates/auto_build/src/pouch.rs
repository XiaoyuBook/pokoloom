//! 随身栏里几格同种方块的账。纯计算，不碰设备。
use crate::{air::Fly, run::STACK};

/// 放 `need` 块该从哪一格取：手上这格够就不换，否则取最靠左够用的一格。
///
/// 每格至少留一块：取空以后格子会消失，选中的就不再是方块。
pub fn pick(stacks: &[u32], active: usize, need: u32) -> Option<usize> {
    let enough = |i: &usize| stacks.get(*i).is_some_and(|&n| n > need);
    Some(active)
        .filter(enough)
        .or_else(|| (0..stacks.len()).find(enough))
}

/// 拆下一块后，从各格读到的数量判断它进了哪一格。
///
/// 游戏按自己的规则叠放，这里不猜：恰好一格多一块、其余不变才算，读不清也不算。
pub fn gained(stacks: &[u32], seen: &[Option<u32>]) -> Option<usize> {
    if stacks.len() != seen.len() {
        return None;
    }
    let mut found = None;
    for (i, (&was, &now)) in stacks.iter().zip(seen).enumerate() {
        match now? {
            n if n == was => {}
            n if n == was + 1 && found.is_none() => found = Some(i),
            _ => return None,
        }
    }
    found
}

/// 开工前把取料推演一遍。中途不够才停，会留下半座建筑，还白耗能量。
pub fn enough(stacks: &[u32], steps: &[Fly]) -> Result<(), String> {
    let (mut stacks, mut active) = (stacks.to_vec(), 0);
    for (i, step) in steps.iter().enumerate() {
        match step {
            Fly::Stamp(size, ..) => {
                let need = size.blocks();
                active = pick(&stacks, active, need).ok_or_else(|| {
                    format!("方块不够：到第 {i} 步要一次放 {need} 块，各格只剩 {stacks:?}，每格至少留一块")
                })?;
                stacks[active] -= need;
            }
            Fly::Eat(_) => {
                let room = stacks.iter_mut().find(|n| **n < STACK);
                *room.ok_or_else(|| format!("装不下：到第 {i} 步各格都已满"))? += 1;
            }
            Fly::Lift(_) | Fly::Dash(..) => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::air::{Size, Tilt};

    fn stamp(size: Size) -> Fly {
        Fly::Stamp(size, Tilt::Flat, 0)
    }

    #[test]
    fn the_hand_is_kept_while_it_lasts() {
        assert_eq!(pick(&[99, 95], 1, 9), Some(1));
        assert_eq!(pick(&[99, 9], 1, 9), Some(0));
        assert_eq!(pick(&[1, 10], 0, 1), Some(1));
        assert_eq!(pick(&[9, 9], 0, 9), None);
        assert_eq!(pick(&[], 0, 1), None);
    }

    #[test]
    fn a_block_must_land_in_exactly_one_stack() {
        let all = |v: [u32; 2]| v.map(Some);
        assert_eq!(gained(&[50, 90], &all([51, 90])), Some(0));
        assert_eq!(gained(&[50, 90], &all([50, 91])), Some(1));
        assert_eq!(gained(&[50, 90], &all([50, 90])), None);
        assert_eq!(gained(&[50, 90], &all([51, 91])), None);
        assert_eq!(gained(&[50, 90], &all([52, 90])), None);
        assert_eq!(gained(&[50, 90], &all([51, 89])), None);
        assert_eq!(gained(&[50, 90], &[Some(51), None]), None);
        assert_eq!(gained(&[50, 90], &[Some(51)]), None);
    }

    #[test]
    fn shortage_is_known_before_taking_off() {
        // 总数够 18 块，但没有一格够第二次放 9 块。
        let twice = [stamp(Size::Nine), stamp(Size::Nine)];
        assert!(enough(&[15, 9], &twice).is_err());
        assert!(enough(&[15, 10], &twice).is_ok());
        assert!(enough(&[19], &twice).is_ok());
        assert!(enough(&[18], &twice).is_err());
        assert!(enough(&[99], &[Fly::Eat(0)]).is_err());
        assert!(enough(&[99, 98], &[Fly::Eat(0)]).is_ok());
        assert!(enough(&[99, 98], &[Fly::Eat(0), Fly::Eat(0)]).is_err());
    }
}
