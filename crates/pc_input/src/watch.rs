//! 判断系统还会不会把键鼠事件交给我们。收不到松开就会一直按下去，而系统不会说钩子失效了。
//!
//! 只做判断，不碰系统：看到的情况由钩子线程每隔一小会儿传进来，自检事件也由它发出。

use crate::Loss;

/// 键盘、鼠标各一个。
pub type Pair = [bool; 2];

/// 此刻看到的情况。
#[derive(Clone, Copy, Debug)]
pub struct Sight {
    /// 装着哪些钩子。
    pub hooked: Pair,
    /// 用户此刻的键鼠会不会经过我们。换到了别的桌面，或前台窗口的权限更高时不会。
    pub reachable: bool,
    /// 正按着东西。
    pub holding: bool,
    /// 电脑最后一次收到键鼠事件的时间。只看有没有变。
    pub last_input: u32,
}

#[derive(Debug, Default)]
pub struct Watch {
    /// 自检事件已经发出，还没有回来。
    missing: Pair,
    /// 上次自检之后的 `Sight::last_input`。
    last_input: Option<u32>,
}
impl Watch {
    /// 返回要发出哪些自检事件。已经收不到事件时返回原因。
    ///
    /// 自检事件会让系统以为有人在用电脑，所以没按着东西、也没人动过键鼠时不发，电脑照常可以睡眠。
    pub fn check(&mut self, sight: Sight) -> Result<Pair, Loss> {
        // 换走桌面时路上的自检事件也回不来，所以先看人在不在。
        if sight.hooked.contains(&true) && !sight.reachable {
            self.missing = Pair::default();
            return Err(Loss::Away);
        }
        if self.missing.contains(&true) {
            self.missing = Pair::default();
            return Err(Loss::Unheard);
        }
        let used = self.last_input != Some(sight.last_input);
        self.missing = sight.hooked.map(|on| on && (sight.holding || used));
        Ok(self.missing)
    }
    /// 自检事件发出去了。它也会改变这个时间，但不算有人动过。
    pub fn sent(&mut self, last_input: u32) {
        self.last_input = Some(last_input);
    }
    /// 自检事件回来了，或者这个钩子刚刚装卸过，路上的不会再回来。
    pub fn settle(&mut self, which: usize) {
        self.missing[which] = false;
    }
}

#[cfg(test)]
mod tests {
    //! 属性测试失败时用 PC_INPUT_SEED=<种子> 重放。

    use super::*;

    struct Random(u64);
    impl Random {
        fn pick(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % n
        }
    }

    /// 假的系统。钩子可能被它悄悄撤掉，从外面看不出来。
    struct System {
        hooked: Pair,
        alive: Pair,
        reachable: bool,
        holding: bool,
        last_input: u32,
    }
    impl System {
        fn new(last_input: u32) -> Self {
            Self {
                hooked: [true; 2],
                alive: [true; 2],
                reachable: true,
                holding: false,
                last_input,
            }
        }
        /// 检查一次。返回发出的自检事件，发现失联时返回原因。
        fn check(&mut self, watch: &mut Watch) -> Result<Pair, Loss> {
            let sent = watch.check(Sight {
                hooked: self.hooked,
                reachable: self.reachable,
                holding: self.holding,
                last_input: self.last_input,
            })?;
            if sent.contains(&true) {
                self.last_input += 1;
                watch.sent(self.last_input);
            }
            let answered = self.answers(sent);
            (0..2)
                .filter(|i| answered[*i])
                .for_each(|i| watch.settle(i));
            Ok(sent)
        }
        /// 发出的自检事件里，哪些会回来。
        fn answers(&self, sent: Pair) -> Pair {
            [0, 1].map(|i| sent[i] && self.alive[i] && self.reachable)
        }
    }

    /// 闲着超过 5 秒之后弹出权限提示，或前台换成管理员权限的窗口：以前不再自检，也就发现不了。
    #[test]
    fn being_cut_off_is_noticed_even_when_idle() {
        let (mut system, mut watch) = (System::new(7), Watch::default());
        for _ in 0..100 {
            assert!(system.check(&mut watch).is_ok());
        }
        system.reachable = false;
        assert_eq!(system.check(&mut watch), Err(Loss::Away));
    }

    /// 闲着时钩子被撤掉，以前界面会一直显示键盘归主机。
    #[test]
    fn a_hook_removed_while_idle_is_noticed_once_someone_is_back() {
        let (mut system, mut watch) = (System::new(7), Watch::default());
        assert!(system.check(&mut watch).is_ok());
        for _ in 0..100 {
            assert_eq!(system.check(&mut watch), Ok([false; 2]), "闲着不发事件");
        }
        system.alive[0] = false;
        assert!(system.check(&mut watch).is_ok());
        system.last_input += 1;
        assert_eq!(system.check(&mut watch), Ok([true; 2]));
        assert_eq!(system.check(&mut watch), Err(Loss::Unheard));
    }

    /// 随机交错按住、松开、有人用电脑、桌面和前台窗口变化、钩子被撤掉和装卸，核对：
    /// 1. 看得出收不到事件时，马上报告，原因是人不在；
    /// 2. 钩子被悄悄撤掉以后，只要按着东西或有人动过键鼠，自检一次就报告，原因是系统不交事件；
    /// 3. 没有失联就不误报；
    /// 4. 没按着东西也没人动过时，一个事件都不发，没装的钩子也不发。
    #[test]
    fn losing_events_is_always_noticed_and_never_imagined() {
        let seeds: Vec<u64> = match std::env::var("PC_INPUT_SEED") {
            Ok(seed) => vec![seed.parse().unwrap()],
            Err(_) => (1..=2000).collect(),
        };
        let (mut losses, mut quiet) = (0, 0);
        for seed in seeds {
            let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
            let (mut system, mut watch) = (System::new(7), Watch::default());
            let mut trace = Vec::new();
            // 上次自检以后有没有人动过，以及发出去却不会回来的自检事件。
            let (mut touched, mut unanswered) = (true, [false; 2]);
            for _ in 0..80 {
                let op = random.pick(20) as usize;
                trace.push(op);
                match op {
                    0 => system.reachable = !system.reachable,
                    1 | 2 => system.alive[op - 1] = false,
                    3..=5 => system.holding = !system.holding,
                    6..=8 => {
                        system.last_input += 1 + random.pick(3) as u32;
                        touched = true;
                    }
                    9 | 10 => {
                        let which = op - 9;
                        system.hooked[which] = !system.hooked[which];
                        system.alive[which] = true;
                        unanswered[which] = false;
                        watch.settle(which);
                    }
                    _ => {
                        let cut_off = system.hooked != [false; 2] && !system.reachable;
                        let lost = cut_off || unanswered != [false; 2];
                        let due = system.holding || touched;
                        let sent = system.check(&mut watch);
                        let context = format!("PC_INPUT_SEED={seed}\n{trace:?}");
                        if lost {
                            // 和真的一样，暂停时卸掉钩子，用户回来以后重新装。
                            let why = if cut_off { Loss::Away } else { Loss::Unheard };
                            assert_eq!(sent, Err(why), "{context}");
                            system = System::new(system.last_input);
                            unanswered = [false; 2];
                            losses += 1;
                            continue;
                        }
                        let expected = system.hooked.map(|on| on && due);
                        assert_eq!(sent, Ok(expected), "{context}");
                        let answered = system.answers(expected);
                        unanswered = [0, 1].map(|i| expected[i] && !answered[i]);
                        touched &= expected == [false; 2];
                        quiet += u32::from(!due);
                    }
                }
            }
        }
        assert!(losses > 1000 && quiet > 1000, "{losses} {quiet}");
    }
}
