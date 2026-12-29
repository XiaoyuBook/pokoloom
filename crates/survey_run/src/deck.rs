//! 照脚本逐个执行动作时的能量把关：能量低于 [`GROUND`] 就落地，之后一个动作也不再发。
//!
//! 违反过的性质：能量不够时不得再发升高或飞行动作。实机反例（2027-03-08）：赶路被拒
//! （15%）之后，外层脚本接着又升高、自由飞了两轮，到 3% 才落地。门槛原先只管 go / to，
//! rise 和程序外发的摇杆都不归它管；现在每个动作之前都查，程序结束时也查，
//! 自由飞也收进程序里当一个动作，外面不再另发。

use crate::energy::FLOOR;

/// 低于这么多就落地、不再执行别的动作。比 [`FLOOR`] 高一截，抵落地本身和读数误差。
pub const GROUND: f32 = FLOOR + 0.05;

/// 脚本要用到的三件事，实机由 `auto_build` 接上，测试里用假的。
pub trait Deck {
    /// 现有能量占满能量的比例。
    fn left(&mut self) -> Result<f32, String>;
    /// 执行一个动作，返回要打印的话。
    fn act(&mut self, op: &str) -> Result<String, String>;
    /// 解除变身落到地面。
    fn land(&mut self) -> Result<(), String>;
}

/// 为什么没做完。
#[derive(Clone, Debug, PartialEq)]
pub enum Halt {
    /// 能量低于门槛，已落地；第几个动作之前、当时还剩多少。
    Low { before: usize, left: f32 },
    /// 能量低于门槛，落地也没成。
    Stuck {
        before: usize,
        left: f32,
        why: String,
    },
    /// 第几个动作没做成。之后的都没有执行；若此时能量已低，`landed` 说明落没落地。
    Failed {
        at: usize,
        why: String,
        landed: Option<Result<(), String>>,
    },
    /// 能量读不到（多半有对话或菜单挡着），什么都没发。
    Blind { before: usize, why: String },
}

/// `land` 以外的动作都要先过能量这一关。
fn gated(op: &str) -> bool {
    op != "land"
}

/// 逐个执行 `ops`。每个动作之前读一次能量：低于 [`GROUND`] 就落地并结束。
/// 动作失败就结束，失败时能量已低也落地。全部做完后能量已低同样落地，免得停在高处等下一次。
/// `said(i, op, 话)` 在每个动作做成后调用。
pub fn drive<D: Deck, S: AsRef<str>>(
    deck: &mut D,
    ops: &[S],
    mut said: impl FnMut(&mut D, usize, &str, &str),
) -> Result<(), Halt> {
    let ground = |deck: &mut D, before: usize, left: f32| match deck.land() {
        Ok(()) => Halt::Low { before, left },
        Err(why) => Halt::Stuck { before, left, why },
    };
    for (i, op) in ops.iter().enumerate() {
        let op = op.as_ref();
        if gated(op) {
            let left = deck.left().map_err(|why| Halt::Blind { before: i, why })?;
            if left < GROUND {
                return Err(ground(deck, i, left));
            }
        }
        match deck.act(op) {
            Ok(text) => said(deck, i, op, &text),
            Err(why) => {
                let landed = match deck.left() {
                    Ok(left) if left < GROUND => Some(deck.land()),
                    _ => None,
                };
                return Err(Halt::Failed { at: i, why, landed });
            }
        }
    }
    if ops.last().is_some_and(|op| gated(op.as_ref()))
        && let Ok(left) = deck.left()
        && left < GROUND
    {
        return Err(ground(deck, ops.len(), left));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每做一个动作掉一截能量；记下做过什么。
    struct Fake {
        left: f32,
        each: f32,
        done: Vec<String>,
        refuse: Option<&'static str>,
        blind: bool,
    }

    impl Fake {
        fn new(left: f32, each: f32) -> Self {
            Self {
                left,
                each,
                done: Vec::new(),
                refuse: None,
                blind: false,
            }
        }
    }

    impl Deck for Fake {
        fn left(&mut self) -> Result<f32, String> {
            if self.blind {
                Err("读不到".into())
            } else {
                Ok(self.left)
            }
        }
        fn act(&mut self, op: &str) -> Result<String, String> {
            self.left -= self.each;
            if self.refuse == Some(op) {
                return Err("被拒".into());
            }
            self.done.push(op.into());
            Ok(String::new())
        }
        fn land(&mut self) -> Result<(), String> {
            self.done.push("LAND".into());
            Ok(())
        }
    }

    fn quiet(_: &mut Fake, _: usize, _: &str, _: &str) {}

    #[test]
    fn enough_energy_runs_everything_and_stays_up() {
        let mut deck = Fake::new(0.9, 0.05);
        assert_eq!(
            drive(&mut deck, &["rise:1940", "go:S,3", "shot:a"], quiet),
            Ok(())
        );
        assert_eq!(deck.done, ["rise:1940", "go:S,3", "shot:a"]);
    }

    /// 实机反例：15% 时还发了 rise 和自由飞。
    #[test]
    fn low_energy_lands_before_any_rise_or_flight() {
        let mut deck = Fake::new(0.15, 0.05);
        let halt = drive(
            &mut deck,
            &["rise:1940", "fly:0,1000,1500", "locate"],
            quiet,
        );
        assert_eq!(
            halt,
            Err(Halt::Low {
                before: 0,
                left: 0.15
            })
        );
        assert_eq!(deck.done, ["LAND"]);
    }

    #[test]
    fn running_low_midway_lands_and_sends_nothing_after() {
        let mut deck = Fake::new(0.30, 0.06);
        let ops = [
            "rise:1940",
            "fly:0,1000,1500",
            "rise:1940",
            "fly:0,-1000,1500",
            "locate",
        ];
        let halt = drive(&mut deck, &ops, quiet);
        assert!(matches!(halt, Err(Halt::Low { before: 2, .. })));
        assert_eq!(deck.done, ["rise:1940", "fly:0,1000,1500", "LAND"]);
    }

    #[test]
    fn a_refused_step_ends_the_run_and_lands_when_low() {
        let mut deck = Fake::new(0.26, 0.04);
        deck.refuse = Some("go:S,9");
        let halt = drive(
            &mut deck,
            &["rise:1940", "go:S,9", "rise:1940", "fly:0,1000,1500"],
            quiet,
        );
        assert!(matches!(
            halt,
            Err(Halt::Failed {
                at: 1,
                landed: Some(Ok(())),
                ..
            })
        ));
        assert_eq!(deck.done, ["rise:1940", "LAND"]);
    }

    #[test]
    fn a_refused_step_with_energy_to_spare_stops_without_landing() {
        let mut deck = Fake::new(0.8, 0.04);
        deck.refuse = Some("locate");
        let halt = drive(&mut deck, &["go:S,2", "locate", "rise:1940"], quiet);
        assert!(matches!(
            halt,
            Err(Halt::Failed {
                at: 1,
                landed: None,
                ..
            })
        ));
        assert_eq!(deck.done, ["go:S,2"]);
    }

    #[test]
    fn finishing_low_lands_instead_of_waiting_aloft() {
        let mut deck = Fake::new(0.24, 0.06);
        let halt = drive(&mut deck, &["rise:1940"], quiet);
        assert!(matches!(halt, Err(Halt::Low { before: 1, .. })));
        assert_eq!(deck.done, ["rise:1940", "LAND"]);
    }

    #[test]
    fn land_itself_is_always_allowed() {
        let mut deck = Fake::new(0.02, 0.0);
        assert_eq!(drive(&mut deck, &["land"], quiet), Ok(()));
        assert_eq!(deck.done, ["land"]);
    }

    #[test]
    fn unreadable_energy_sends_nothing() {
        let mut deck = Fake::new(0.9, 0.05);
        deck.blind = true;
        let halt = drive(&mut deck, &["rise:1940"], quiet);
        assert!(matches!(halt, Err(Halt::Blind { before: 0, .. })));
        assert!(deck.done.is_empty());
    }
}
