//! 飘浮放置的端到端离线测试：合成的俯视场面随模拟手柄的按键切换，
//! 走正式的采集、识别、按键与记录链路。
use super::*;
use crate::{
    air::{Fly, Hang, Sky},
    record::{Cells, Header, Record, Step as Entry},
    rig::{
        Played,
        offline::{actions, stamp as stamp_frame, with_site},
    },
    run::fly::Steady,
    wire::{
        plain::{Plain, Voxel},
        tests::{
            AT, CLAY, Ground, Hint, Picture, SAND, STONE, Scene, TARGET, beds, block, cell, ghost,
            plain,
        },
    },
};
use input_port::manual::StickPosition;
use input_port::sim::{Observed, SimLink};
use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// 模拟板现在是否按着 ZL，到现在为止按过几次 ZL+A。
fn pad(board: &SimLink) -> (bool, usize) {
    board.with_device(|d| {
        let (mut zl, mut presses, mut down) = (false, 0, false);
        for e in d.trace() {
            let keys = match e {
                Observed::Pad(p) => p.keys,
                Observed::Dual(c) if c.key == Some(input_port::sim::Key::Zl) => [32, 0],
                Observed::Dual(c) if c.key == Some(input_port::sim::Key::A) => [0, 2],
                Observed::Dual(_) => [0, 0],
                _ => continue,
            };
            zl = keys[0] & 32 != 0;
            let a = keys[1] & 2 != 0;
            presses += usize::from(a && !down);
            down = a;
        }
        (zl, presses)
    })
}

/// 这次按住 ZL 以来，预览被调高了几层（点一下十字键的上加一层、下减一层）。松开就归零。
fn lift(board: &SimLink) -> i32 {
    board.with_device(|d| {
        let (mut lift, mut down) = (0, [false; 2]);
        for e in d.trace() {
            let keys = match e {
                Observed::Pad(p) => p.keys[0],
                Observed::Dual(c) if c.key == Some(input_port::sim::Key::Zl) => 32,
                Observed::Dual(_) => 0,
                _ => continue,
            };
            if keys & 32 == 0 {
                (lift, down) = (0, [false; 2]);
                continue;
            }
            let now = [keys & 8 != 0, keys & 1 != 0];
            lift += i32::from(now[0] && !down[0]) - i32::from(now[1] && !down[1]);
            down = now;
        }
        lift
    })
}

/// 手里的方块现在是不是收起来了：拿着时按一下 B 收起，收起后按 ZL 取出。
fn stowed(board: &SimLink) -> bool {
    board.with_device(|d| {
        let (mut stowed, mut down) = (false, [false; 2]);
        for e in d.trace() {
            let keys = match e {
                Observed::Pad(p) => p.keys,
                Observed::Dual(c) if c.key == Some(input_port::sim::Key::Zl) => [32, 0],
                Observed::Dual(_) => [0, 0],
                _ => continue,
            };
            let now = [keys == [0, 1], keys[0] & 32 != 0];
            if now[0] && !down[0] {
                stowed = true;
            }
            if now[1] && !down[1] {
                stowed = false;
            }
            down = now;
        }
        stowed
    })
}

/// 按下 ZL+A 之前是 `before`，之后是 `after`；按住 ZL 时提示行是 `held`，松开时显示块数。
/// 按键之前按住 ZL 点十字键的上下，预览跟着升降（只画到调高一层），别的东西不动。
///
/// 按键之后照实机的样子：预览已经被新方块挤到别处，再点十字键的上它不动；按 B 收起方块，
/// 预览就没了，按 ZL 取出来又回到原处。
fn world<P: Picture>(
    before: &P,
    after: &P,
    held: Hint,
) -> impl FnMut(&SimLink) -> Arc<Vec<u8>> + Send + 'static + use<P> {
    world_from(before, after, held, 0)
}

/// 同 [`world`]，两个场面画的是预览已经调高 `base` 层时的样子（目标比角色高 `base` 层）。
fn world_from<P: Picture>(
    before: &P,
    after: &P,
    held: Hint,
    base: i32,
) -> impl FnMut(&SimLink) -> Arc<Vec<u8>> + Send + 'static + use<P> {
    world_seen(before, before, after, held, base)
}

/// 同 [`world_from`]，但按键之前松开 ZL 时看到的是 `loose`：没按住的预览可以在别处。
fn world_seen<P: Picture>(
    loose: &P,
    before: &P,
    after: &P,
    held: Hint,
    base: i32,
) -> impl FnMut(&SimLink) -> Arc<Vec<u8>> + Send + 'static + use<P> {
    let draw = |loose: &P, scene: &P, lifted: &P| {
        [
            loose.frame(Hint::Released),
            scene.frame(held),
            lifted.frame(held),
            loose.frame(Hint::Stowed),
        ]
    };
    let frames = [
        draw(loose, before, &before.lifted(1)),
        draw(after, after, after),
    ];
    move |board| {
        let (zl, presses) = pad(board);
        let which = if stowed(board) {
            3
        } else if zl {
            1 + (lift(board) - base).clamp(0, 1)
        } else {
            0
        };
        frames[usize::from(presses > 0)][which as usize].clone()
    }
}

fn job(site: &mut Site, path: &Path) {
    job_for(site, path, Cells::new(), TARGET);
}

/// 同 [`job`]，场地上已有 `existing`，这一步放 `target`。
fn job_for(site: &mut Site, path: &Path, existing: Cells, target: Cell) {
    site.job = Some(
        Record::start(
            Record::new_file(path).unwrap(),
            Header {
                binding: Default::default(),
                existing,
                stock: vec![13],
                build: vec![Entry {
                    phase: "build".into(),
                    index: 0,
                    pose: Default::default(),
                    motion: Default::default(),
                    cells: Cells::from([target]),
                }],
                fly: true,
            },
            site.eye.key().unwrap(),
            vec![0; 96],
        )
        .unwrap(),
    );
}

/// 按计划放一块，返回结果和按过几次 ZL+A。
fn stamp<P: Picture>(
    before: &P,
    after: &P,
    held: Hint,
    check: impl FnOnce(&mut Site, Result<Sky, String>, usize),
) {
    stamp_around(before, after, held, Cells::new(), check);
}

/// 同 [`stamp`]，另给场地上要避开的格子。
fn stamp_around<P: Picture>(
    before: &P,
    after: &P,
    held: Hint,
    fixed: Cells,
    check: impl FnOnce(&mut Site, Result<Sky, String>, usize),
) {
    with_site(world(before, after, held), |site, board, path| {
        job(site, path);
        let sky = Sky::new(Cells::new(), fixed, AT).aligned();
        let step = Fly::Stamp(sky.hand.size, sky.hand.tilt, 0);
        let done = site.fly("build", sky, &[step], 0).map_err(|h| h.why);
        check(site, done, pad(board).1);
    });
}

fn placed(before: &Scene) -> Scene {
    Scene {
        blocks: vec![TARGET],
        preview: vec![cell(0, 1, 1)],
        count: before.count - 1,
        ..before.clone()
    }
}

/// 议题 #97：真实的预览是半透明方块、地面有纹理和影子，放置要能走完并记进账本。
/// 修复前这一步走的是固定颜色与 9×9 标记的旧判据，在按键前就停下。
#[test]
fn repair_float_stamp_is_confirmed_on_realistic_frames() {
    for ground in [Ground::Seam, Ground::Grass] {
        let before = Scene {
            ground,
            cloud: Some((0.5, false)),
            ..Scene::default()
        };
        // 放下之后云影挪了一点，整体也暗了一点，新方块的影子落在右边的邻格。
        let after = Scene {
            cloud: Some((0.56, false)),
            light: 0.96,
            ..placed(&before)
        };
        stamp(&before, &after, Hint::Place, |site, done, presses| {
            let sky = done.unwrap_or_else(|e| panic!("{ground:?}: {e}"));
            assert!(sky.blocks.contains(&TARGET));
            assert_eq!(presses, 1);
            assert_eq!(site.stacks(), [12]);
            let job = site.job().unwrap();
            assert!(!job.has_pending());
            assert!(job.owned().contains(&TARGET));
        });
    }
}

/// 认不准就在按键前停：没有发过 ZL+A，账本里也没有待确认的放置。
#[test]
fn float_stamp_stops_before_the_press() {
    let good = Scene::default();
    let cases = [
        (
            "预览在右边的邻格",
            Scene {
                preview: vec![cell(1, 0, 1)],
                ..good.clone()
            },
            Hint::Place,
            "预览",
        ),
        (
            "目标格已被占用",
            Scene {
                blocks: vec![TARGET],
                preview: vec![cell(0, 1, 1)],
                ..good.clone()
            },
            Hint::Place,
            "已有方块",
        ),
        (
            "镜头偏航",
            Scene {
                yaw: 10.0,
                ..good.clone()
            },
            Hint::Place,
            "偏航",
        ),
        ("替换模式", good.clone(), Hint::Replace, "放置模式"),
        (
            "红色预览",
            Scene {
                red: true,
                ..good.clone()
            },
            Hint::Place,
            "红",
        ),
    ];
    for (name, before, held, why) in cases {
        stamp(&before, &placed(&before), held, |site, done, presses| {
            let err = done.unwrap_err();
            assert!(err.contains(why), "{name}: {err}");
            assert_eq!(presses, 0, "{name}");
            assert_eq!(site.stacks(), [13], "{name}");
            let job = site.job().unwrap();
            assert!(!job.has_pending(), "{name}");
            assert!(job.owned().is_empty(), "{name}");
        });
    }
}

/// 按键之后对不上：只按过一次，不重按；放置留在待确认，不记成已放。
#[test]
fn float_stamp_is_not_confirmed_when_the_world_disagrees() {
    let before = Scene::default();
    let cases = [
        ("什么都没变", Scene { ..before.clone() }, "没有出现方块"),
        (
            "数量少了但目标格没变",
            Scene {
                count: 12,
                ..before.clone()
            },
            "没有出现方块",
        ),
        (
            "方块落在右边的邻格",
            Scene {
                blocks: vec![cell(1, 0, 1)],
                preview: vec![cell(1, 1, 1)],
                count: 12,
                ..before.clone()
            },
            "放置后未能确认",
        ),
        (
            "目标格有了方块但数量没少",
            Scene {
                count: 13,
                ..placed(&before)
            },
            "扣减",
        ),
    ];
    for (name, after, why) in cases {
        stamp(&before, &after, Hint::Place, |site, done, presses| {
            let err = done.unwrap_err();
            assert!(err.contains(why), "{name}: {err}");
            assert_eq!(presses, 1, "{name}");
            let job = site.job().unwrap();
            assert!(job.has_pending(), "{name}");
            assert!(job.owned().is_empty(), "{name}");
        });
    }
}

/// 第几次推杆（从 1 数起）时，向右满推一毫秒镜头转几度。
type Rate = fn(usize) -> f32;

/// 会转的镜头。右摇杆往右满推时偏航每毫秒变 `rate` 度（实机约 0.08），推得浅按比例慢；
/// 推完杆 `lag` 毫秒之后采到的画面才是转过之后的样子。转了多少全按手柄脚本规定的行程与
/// 时长算，画面按它标的采集时刻来画，所以结果与机器快慢、线程怎么调度都无关。
#[derive(Clone)]
struct Camera {
    start: f32,
    rate: Rate,
    lag: u64,
    /// 画面上总是看不到最近的这么多推：标定的延迟比真实的短，读到的全是旧画面。按推数算，
    /// 不按过了多久算，否则机器一慢，旧画面就等成了新画面。
    stale: usize,
    /// 每一推的头这么多毫秒镜头不转。
    dead: u64,
    log: Played,
}

impl Camera {
    fn new(start: f32, rate: Rate, lag: u64) -> Self {
        Self {
            start,
            rate,
            lag,
            stale: 0,
            dead: 0,
            log: Played::default(),
        }
    }
    /// 实机录像里量到的样子：满推 40 毫秒转 1° 上下、48 毫秒转 3°、89 毫秒转 12°。
    fn real(start: f32, lag: u64) -> Self {
        Self {
            dead: 30,
            ..Self::new(start, |_| 0.2, lag)
        }
    }
    /// 标着 `at` 时刻的画面上看得到的偏航；`None` 为主机里此刻真正的偏航。
    fn yaw(&self, at: Option<u64>) -> f32 {
        let (mut yaw, mut n) = (self.start, 0);
        let log = self.log.lock().unwrap();
        let pushes: Vec<_> = log.iter().filter(|p| p.0.right.x != 0).collect();
        let shown = pushes.len().saturating_sub(self.stale);
        for &&(pad, ms, end) in &pushes {
            n += 1;
            if at.is_none_or(|at| n <= shown && at >= end + self.lag) {
                let part = f32::from(pad.right.x) / f32::from(StickPosition::FULL);
                yaw += (self.rate)(n) * part * ms.saturating_sub(self.dead) as f32;
            }
        }
        yaw
    }
    /// 右摇杆往左右各推过几次，以及折合满推一共多少毫秒。
    fn pushes(&self) -> (usize, f32) {
        let log = self.log.lock().unwrap();
        let pushes = log.iter().filter(|p| p.0.right.x != 0);
        let spent = pushes
            .clone()
            .map(|p| f32::from(p.0.right.x.abs()) / f32::from(StickPosition::FULL) * p.1 as f32)
            .sum();
        (pushes.count(), spent)
    }
    /// 画面来源：场面按当时看得到的偏航现画，按过 ZL+A 之后目标格变成方块。
    fn world(&self, before: &Scene) -> impl FnMut(&SimLink) -> Arc<Vec<u8>> + Send + 'static {
        let (camera, before) = (self.clone(), before.clone());
        let mut drawn = HashMap::<(i32, bool, bool, i32, bool), Arc<Vec<u8>>>::new();
        move |board| {
            let yaw = camera.yaw(Some(stamp_frame()));
            let (zl, presses) = pad(board);
            // 放下之后预览被挤到新方块顶上，再点十字键的上它不动。
            // 画面是旧的，刚点的十字键也还看不到。
            let up = if zl && presses == 0 && camera.stale == 0 {
                lift(board).clamp(0, 1)
            } else {
                0
            };
            let key = (
                (yaw * 4.0).round() as i32,
                zl,
                presses > 0,
                up,
                stowed(board),
            );
            drawn
                .entry(key)
                .or_insert_with(|| {
                    let hint = match (key.4, zl) {
                        (true, _) => Hint::Stowed,
                        (false, true) => Hint::Place,
                        (false, false) => Hint::Released,
                    };
                    Scene {
                        yaw: key.0 as f32 / 4.0,
                        ..if key.2 {
                            placed(&before)
                        } else {
                            before.clone()
                        }
                    }
                    .lifted(up)
                    .frame(hint)
                })
                .clone()
        }
    }
    /// 在这台镜头前放一块，采集延迟标成 `latency`。
    fn stamp(
        &self,
        before: &Scene,
        latency: u64,
        check: impl FnOnce(&mut Site, Result<Sky, Halt>, &SimLink),
    ) {
        with_site(self.world(before), |site, board, path| {
            site.pad.tell(self.log.clone());
            site.memory.target.as_mut().unwrap().latency_ms = latency;
            job(site, path);
            let sky = Sky::new(Cells::new(), Cells::new(), AT).aligned();
            let step = Fly::Stamp(sky.hand.size, sky.hand.tilt, 0);
            let done = site.fly("build", sky, &[step], 0);
            check(site, done, board);
        });
    }
    /// 只在这台镜头前把镜头转正，不放置：放置前做的就是这一步（`Site::square_camera`）。
    fn square(&self, latency: u64, check: impl FnOnce(Result<String, String>, &SimLink)) {
        with_site(self.world(&Scene::default()), |site, board, _| {
            site.pad.tell(self.log.clone());
            site.memory.target.as_mut().unwrap().latency_ms = latency;
            let done = site.square_camera(AT, Hang::Over, true);
            check(done, board);
        });
    }
}

/// 实机发现：按标准流程起飞后镜头偏航十几度，按住 ZL 不会把镜头转正，5° 的容差永远过不了，
/// 一块也放不下去。程序须自己把镜头转正：量偏航、推右摇杆、再量，对正之后才放。
/// 镜头转得快慢、往哪边转都不写死，由试探量出来。
#[test]
fn repair_camera_yaw_is_corrected_before_the_stamp() {
    // 起始偏航、右推每毫秒转几度：实机的样子、慢一半、快一倍、方向相反、每次快慢不一。
    let cases: [(f32, Rate); 7] = [
        (16.0, |_| 0.08),
        (-14.0, |_| 0.08),
        (16.0, |_| 0.04),
        (12.0, |_| 0.16),
        (16.0, |_| -0.08),
        (20.0, |n| [0.1, 0.07, 0.09, 0.06][n % 4]),
        (-23.0, |_| 0.08),
    ];
    let turned = |camera: &Camera, start: f32| {
        let (end, (pushes, spent)) = (camera.yaw(None), camera.pushes());
        assert!(end.abs() <= 5.0, "{start}°：停在 {end}°");
        assert!((1..=10).contains(&pushes), "{start}°：推了 {pushes} 次");
        assert!(spent <= 600.0, "{start}°：折合满推 {spent} 毫秒");
    };
    // 头一例走完整的一次放置：转正之后才放下、入账。
    let (start, rate) = cases[0];
    let camera = Camera::new(start, rate, 400);
    camera.stamp(&Scene::default(), 400, |site, done, board| {
        let sky = done.unwrap_or_else(|h| panic!("{start}°：{}", h.why));
        turned(&camera, start);
        assert!(sky.blocks.contains(&TARGET));
        assert_eq!(pad(board).1, 1);
        assert_eq!(site.stacks(), [12]);
        assert!(!site.job().unwrap().has_pending());
    });
    // 其余各例只走放置前的那一步：把镜头转正。最后几例照实机的响应来，起始偏航也照实机
    // 见过的大小（27°），以及允许的上限附近。
    let rest = cases.into_iter().skip(1);
    for camera in rest
        .map(|(start, rate)| Camera::new(start, rate, 400))
        .chain([10.7, 27.0, -27.0, 34.0, -33.0].map(|start| Camera::real(start, 400)))
    {
        let start = camera.start;
        camera.square(400, |done, board| {
            done.unwrap_or_else(|e| panic!("{start}° {}：{e}", (camera.rate)(1)));
            turned(&camera, start);
            assert_eq!(pad(board), (false, 0));
        });
    }
}

/// 评审必改 1：推完杆只等 250 毫秒就量，采集延迟 900 毫秒时读到的全是推之前的旧画面，
/// 把旧读数当成这一推的结果，镜头被推到 -19° 却报“已对正”。修复前这里报已对正，主机里
/// 的镜头却停在十几度开外；现在每一推都等够采集延迟、画面停住再量，延迟长短不影响结果。
#[test]
fn repair_camera_is_measured_only_after_the_capture_delay() {
    // 最后一种要推好几下才转得正：不等延迟就量，读到的全是旧画面，凑不巧。
    for camera in [
        Camera::new(16.0, |_| 0.08, 900),
        Camera::new(-12.0, |_| 0.08, 1500),
        Camera::new(16.0, |_| 0.08, 300),
        Camera::real(27.0, 1500),
    ] {
        let (start, lag) = (camera.start, camera.lag);
        camera.square(lag, |done, _| {
            done.unwrap_or_else(|e| panic!("{start}° 延迟 {lag}：{e}"));
            let end = camera.yaw(None);
            assert!(end.abs() <= 5.0, "{start}° 延迟 {lag}：主机里停在 {end}°");
        });
    }
    // 标定的延迟比真实的短（标错了）：每次读到的都是最近一两推之前的旧画面。永远看不到转动的，
    // 试探完就停；看得到前几推的，可能自以为转正了——但画面既然是旧的，按住 ZL 点十字键也看不到
    // 预览跟着动，所以不管转成什么样，都不按放置键。
    for (start, rate, stale) in [
        (16.0, (|_| 0.08) as Rate, usize::MAX),
        (16.0, |_| 0.08, 1),
        (16.0, |_| 0.16, 2),
    ] {
        let camera = Camera {
            stale,
            ..Camera::new(start, rate, 400)
        };
        camera.stamp(&Scene::default(), 400, |_, done, board| {
            let why = done.err().unwrap().why;
            let name = format!("{start}° 看不到最近 {stale} 推：{why}");
            assert_eq!(pad(board).1, 0, "{name}");
            assert!(camera.pushes().1 <= 600.0, "{name}");
            if stale == usize::MAX {
                assert!(why.contains("镜头没有转"), "{name}");
                assert!(camera.yaw(None).abs() < 45.0, "{name}");
            } else {
                assert!(why.contains("它不是预览"), "{name}");
            }
        });
    }
}

/// 实机：六成行程推 40 毫秒转过 11°，超过“远比预期多”的线，镜头却正好转正了，照样停了机。
/// 读数已经正了就再量一次，还是正的便接受；一推转过 20° 以上的，读数再正也停：可能转到了别的象限。
#[test]
fn a_push_that_overshoots_the_guess_but_lands_square_is_taken() {
    let camera = Camera::new(11.0, |n| if n == 2 { 0.47 } else { 0.0 }, 400);
    camera.square(400, |done, _| {
        let said = done.unwrap_or_else(|e| panic!("{e}"));
        assert!(said.contains("重量"), "{said}");
        assert_eq!(camera.pushes().0, 2, "{said}");
        assert!(camera.yaw(None).abs() <= 5.0, "{said}");
    });
    // 转得同样快、没有转正的，照旧停。
    for (start, rate) in [(24.0, (|_| 1.9) as Rate), (20.0, |_| 0.9)] {
        let camera = Camera::new(start, rate, 400);
        camera.square(400, |done, _| {
            let why = done.unwrap_err();
            assert!(why.contains("远比预期多"), "{start}°：{why}");
            assert_eq!(camera.pushes().0, 1, "{start}°：{why}");
        });
    }
}

/// 镜头本来就正：不推右摇杆，照常放下。
#[test]
fn camera_already_square_is_left_alone() {
    let camera = Camera::new(2.0, |_| 0.08, 400);
    camera.stamp(&Scene::default(), 400, |_, done, board| {
        done.unwrap_or_else(|h| panic!("{}", h.why));
        assert_eq!(camera.pushes().0, 0);
        assert_eq!(pad(board).1, 1);
    });
    for start in [0.0, -2.5] {
        let camera = Camera::new(start, |_| 0.08, 400);
        camera.square(400, |done, _| {
            done.unwrap_or_else(|e| panic!("{start}°：{e}"));
            assert_eq!(camera.pushes().0, 0, "{start}°");
        });
    }
}

/// 转不正的一例：名字、场面、镜头、该报什么、推了几次杆。
type Stuck = (
    &'static str,
    Scene,
    Camera,
    &'static str,
    std::ops::RangeInclusive<usize>,
);

/// 转不正就停：不按放置键，账本里没有待确认的放置；停在能垂直落地的地方，按可控停机收工。
/// 不管镜头怎么响应，主机里真正的偏航始终到不了分不清象限的 45°。
#[test]
fn camera_that_will_not_square_stops_before_the_press() {
    let clear = Scene::default();
    // 面前什么立方体都没有：量不出偏航，一次也不推。
    let bare = Scene {
        preview: vec![],
        ..clear.clone()
    };
    // 评审必改 1：左边有一块已放的方块，镜头甩过 45° 之后它正好落在“正前方”的位置上。
    let beside = Scene {
        blocks: vec![cell(-1, 0, 0)],
        ..clear.clone()
    };
    let at = |start: f32, rate: Rate| Camera::new(start, rate, 400);
    let cases: [Stuck; 9] = [
        (
            "摇杆没有反应：四档试探都看不出变化",
            clear.clone(),
            at(16.0, |_| 0.0),
            "没有转",
            4..=4,
        ),
        (
            "试探量出方向之后，镜头却朝另一边转",
            clear.clone(),
            at(16.0, |n| if n <= 3 { 0.08 } else { -0.08 }),
            "相反",
            4..=4,
        ),
        (
            "试探之后响应忽然小了十倍",
            clear.clone(),
            at(20.0, |n| if n <= 3 { 0.08 } else { 0.008 }),
            "幅度与预期不符",
            4..=4,
        ),
        (
            "转得太猛：修复前试探的一推就甩过四十度，现在三成行程的一推转了十度就停",
            clear.clone(),
            at(16.0, |_| 0.9),
            "远比预期多",
            1..=1,
        ),
        (
            "评审反例：起始 25°、每毫秒 1.35°，修复前一路推到 -198°",
            beside.clone(),
            at(25.0, |_| 1.35),
            "远比预期多",
            1..=1,
        ),
        (
            "起始偏航超过 35°：不推",
            clear.clone(),
            at(36.5, |_| 0.08),
            "不自动校正",
            0..=0,
        ),
        (
            "起始偏航超过 35°（另一边）：不推",
            clear.clone(),
            at(-36.5, |_| 0.08),
            "不自动校正",
            0..=0,
        ),
        (
            "转得太慢：累计推杆到了上限",
            clear.clone(),
            at(30.0, |_| 0.03),
            "上限",
            3..=10,
        ),
        (
            "量不出偏航",
            bare,
            at(16.0, |_| 0.08),
            "量不出镜头偏航",
            0..=0,
        ),
    ];
    for (name, before, camera, why, pushes) in cases {
        camera.stamp(&before, 400, |site, done, board| {
            let halt = done.err().unwrap_or_else(|| panic!("{name}：放下去了"));
            assert!(halt.why.contains(why), "{name}: {}", halt.why);
            let (count, spent) = camera.pushes();
            assert!(pushes.contains(&count), "{name}: 推了 {count} 次");
            assert!(spent <= 600.0, "{name}: 折合满推 {spent} 毫秒");
            let end = camera.yaw(None);
            assert!(end.abs() < 45.0, "{name}: 主机里转到了 {end}°");
            assert_eq!(pad(board).1, 0, "{name}");
            assert_eq!(site.stacks(), [13], "{name}");
            let job = site.job().unwrap();
            assert!(!job.has_pending() && job.owned().is_empty(), "{name}");
            // 推过杆之后停下的，都按可控停机处理，收工时解除变身。
            if count > 0 {
                assert!(site.controlled, "{name}");
            }
        });
    }
}

/// 实机（run 5）：悬停时同一幅静止画面的读数在 +4.4° 与 +8.6° 之间跳，“连着两张一致”等不到，
/// 在半空里停下。改为凑够五张停住不动的画面上的读数取中位数。画面还在动时之前的读数作废；
/// 个别画面量不出来不算数，也不拖累别的；五张相差太大不采信。
#[test]
fn repair_yaw_is_the_median_of_five_still_looks() {
    let look = |yaw: f32| {
        Scene {
            yaw,
            ..Scene::default()
        }
        .shot()
        .thumb()
    };
    let (still, turned) = (look(0.0), look(10.0));
    let feed = |steady: &mut Steady, yaws: &[f32]| {
        yaws.iter()
            .map(|&y| steady.see(Ok(y), still.clone()))
            .collect::<Vec<_>>()
    };
    let mut steady = Steady::default();
    assert_eq!(
        feed(&mut steady, &[4.4, 8.6, 4.4, 4.5, 8.5]),
        [None, None, None, None, Some(4.5)]
    );
    // 中间有一张量不出来：跳过它，凑够五张照样算。
    let mut steady = Steady::default();
    assert_eq!(feed(&mut steady, &[1.0, 1.2]), [None; 2]);
    assert_eq!(steady.see(Err("角色被遮挡".into()), still.clone()), None);
    assert_eq!(feed(&mut steady, &[0.8, 1.1, 9.0]), [None, None, Some(1.1)]);
    // 画面动了：之前的都不算，从头凑。
    let mut steady = Steady::default();
    assert_eq!(feed(&mut steady, &[10.0; 4]), [None; 4]);
    assert_eq!(steady.see(Ok(0.0), turned.clone()), None);
    assert!(steady.why.contains("还在动"), "{}", steady.why);
    for n in 0..4 {
        assert_eq!(steady.see(Ok(0.0), turned.clone()).is_some(), n == 3, "{n}");
    }
    // 五张相差太大：不采信，只留最近的接着看。
    let mut steady = Steady::default();
    assert_eq!(feed(&mut steady, &[-9.0, 2.0, 2.0, 2.0, 2.0]), [None; 5]);
    assert!(steady.why.contains("相差太大"), "{}", steady.why);
    assert_eq!(feed(&mut steady, &[2.2]), [Some(2.0)]);
}

/// 同上，提示行按各个场面自己的画。
fn feed_as_is(scenes: &[Scene]) -> impl FnMut(&mut Site) -> Result<Shot, String> + use<> {
    let frames: Vec<_> = scenes.iter().map(Scene::bytes).collect();
    let mut next = 0;
    move |_| {
        use vision_ops::pixel::RgbaImage;
        let bytes = frames[next.min(frames.len() - 1)].to_vec();
        next += 1;
        let image = RgbaImage::new(crate::sight::WIDTH, crate::sight::HEIGHT, bytes).unwrap();
        Ok(Shot::new(image).unwrap())
    }
}

/// 评审必改 1，走完整的施工链路：方块落到了后面一格，预览留在目标格，库存也少了一块。
/// 旧判据把它记成目标格已放好；现在按过一次键之后停下，这次放置留在待确认。
#[test]
fn repair_block_landing_behind_is_left_pending() {
    let behind = cell(0, 0, 2);
    for (ground, color) in [([110.0, 170.0, 82.0], CLAY), (SAND, STONE)] {
        let before = plain(ground);
        let after = Plain {
            voxels: vec![ghost(TARGET, 0.34), block(behind, color)],
            count: 12,
            ..before.clone()
        };
        stamp(&before, &after, Hint::Place, |site, done, presses| {
            let err = done.unwrap_err();
            assert!(err.contains("放置后未能确认"), "{ground:?}: {err}");
            assert_eq!(presses, 1, "{ground:?}");
            assert_eq!(site.stacks(), [13], "{ground:?}");
            let job = site.job().unwrap();
            assert!(job.has_pending(), "{ground:?}");
            assert!(!job.owned().contains(&TARGET), "{ground:?}");
        });
        // 同一套画法下，方块真的落在目标格：照常确认、入账。
        let right = Plain {
            voxels: vec![block(TARGET, color), ghost(behind, 0.34)],
            ..after.clone()
        };
        stamp(&before, &right, Hint::Place, |site, done, presses| {
            done.unwrap_or_else(|e| panic!("{ground:?}: {e}"));
            assert_eq!((presses, site.stacks()), (1, &[12][..]), "{ground:?}");
            let job = site.job().unwrap();
            assert!(
                !job.has_pending() && job.owned().contains(&TARGET),
                "{ground:?}"
            );
        });
    }
}

/// 评审必改 2、3，走完整的施工链路：这些画面上都不能发出 ZL+A。
#[test]
fn repair_float_stamp_refuses_what_is_not_a_legal_preview() {
    let grass = [110.0, 170.0, 82.0];
    let cases: [(&str, Plain); 4] = [
        (
            "白天沙地上淡淡的红色预览",
            Plain {
                voxels: vec![(TARGET, Voxel::Ghost([225.0, 68.0, 62.0], 0.26))],
                ..plain(SAND)
            },
        ),
        (
            "目标格已有一块没入账的石块，预览被挤到上面，淡得看不见",
            Plain {
                voxels: vec![block(TARGET, STONE), ghost(cell(0, 1, 1), 0.34)],
                ..plain([243.0, 242.0, 239.0])
            },
        ),
        (
            "没有预览，平地上有一块同形的石板",
            Plain {
                slabs: vec![([-0.62, 0.62, 0.5, 3.16], [185.0, 175.0, 155.0])],
                voxels: vec![],
                ..plain(grass)
            },
        ),
        (
            "夜里的红色预览",
            Plain {
                light: 0.45,
                voxels: vec![(TARGET, Voxel::Ghost([235.0, 60.0, 50.0], 0.5))],
                ..plain(grass)
            },
        ),
    ];
    for (name, before) in cases {
        stamp(&before, &before, Hint::Place, |site, done, presses| {
            let err = done.unwrap_err();
            assert_eq!(presses, 0, "{name}: {err}");
            assert_eq!(site.stacks(), [13], "{name}");
            let job = site.job().unwrap();
            assert!(!job.has_pending() && job.owned().is_empty(), "{name}");
        });
    }
    let night = Scene {
        ground: Ground::Grass,
        red: true,
        light: 0.26,
        ..Scene::default()
    };
    stamp(&night, &night, Hint::Place, |_, done, presses| {
        assert!(done.is_err());
        assert_eq!(presses, 0);
    });
}

/// 评审第二轮必改 2：长得像合法预览、单看一张画面分不出来的三样东西。修复前三例都通过了
/// 全部外观规则、发出了 ZL+A。现在不靠“长得像不像”：把预览调高一层，它们都不会跟着动，
/// 在按放置键之前停下。
#[test]
fn repair_what_does_not_follow_the_nudge_is_not_the_preview() {
    let (mud, grass) = ([125.0, 120.0, 110.0], [110.0, 170.0, 82.0]);
    // 远处一片浅沙地：被挤到上面一格的预览正好衬在它上面。
    let mut sands = beds();
    sands.push(([-30.0, 30.0, 3.8, 40.0], [243.0, 242.0, 239.0]));
    // 平地上与目标格投影外框吻合的一块浅色石板。
    let mut paved = beds();
    paved.push(([-0.62, 0.62, 0.5, 3.16], [185.0, 180.0, 170.0]));
    let cases: [(&str, Plain); 3] = [
        (
            "目标格已被一块没入账的浅灰石块占着，白色预览被挤到上面一格",
            Plain {
                ground: mud,
                slabs: sands,
                voxels: vec![
                    block(TARGET, [185.0, 185.0, 180.0]),
                    ghost(cell(0, 1, 1), 0.34),
                ],
                ..Plain::default()
            },
        ),
        (
            "没有方块也没有预览，平地上一块同形的浅色石板",
            Plain {
                ground: mud,
                slabs: paved,
                voxels: vec![],
                ..Plain::default()
            },
        ),
        (
            "目标格里是一团淡青白的半透明物，没有预览",
            Plain {
                voxels: vec![(TARGET, Voxel::Mist([215.0, 240.0, 250.0], 0.38))],
                ..plain(grass)
            },
        ),
    ];
    for (name, before) in cases {
        stamp(&before, &before, Hint::Place, |site, done, presses| {
            let err = done.unwrap_err();
            assert_eq!(presses, 0, "{name}: {err}");
            assert_eq!(site.stacks(), [13], "{name}");
            let job = site.job().unwrap();
            assert!(!job.has_pending() && job.owned().is_empty(), "{name}");
        });
    }
}

/// 评审第二轮必改 3：方块落到了后面一格，它下半截的颜色和影子里的草地一样，影子又正好投进
/// 空着的目标格。修复前三道外观门禁同时失效，空的目标格被记成已放好。现在放置后重新按住
/// ZL 把预览调高一层：还留在目标格的预览跟着动了；预览挪走了的，目标格里只是暗了一层。
/// 两种都不入账，这次放置留在待确认。
#[test]
fn repair_a_shadow_over_the_empty_target_is_not_a_block() {
    let (behind, moss) = (cell(0, 0, 2), [82.5, 127.5, 61.5]);
    let before = Plain {
        sun: Some([0.0, 1.0, 1.1]),
        band: Some((0.35, moss)),
        ..plain([110.0, 170.0, 82.0])
    };
    for (name, preview) in [
        ("预览还留在目标格", TARGET),
        ("预览挪到了后面那块的上面", cell(0, 1, 2)),
    ] {
        let after = Plain {
            voxels: vec![ghost(preview, 0.34), block(behind, CLAY)],
            count: 12,
            ..before.clone()
        };
        stamp(&before, &after, Hint::Place, |site, done, presses| {
            let err = done.expect_err(name);
            assert_eq!(presses, 1, "{name}: {err}");
            assert_eq!(site.stacks(), [13], "{name}");
            let job = site.job().unwrap();
            assert!(job.has_pending(), "{name}");
            assert!(!job.owned().contains(&TARGET), "{name}");
        });
    }
    // 同样的光照下方块真的落在目标格：照常确认、入账。
    let right = Plain {
        voxels: vec![block(TARGET, CLAY), ghost(cell(0, 1, 1), 0.34)],
        count: 12,
        ..before.clone()
    };
    stamp(&before, &right, Hint::Place, |site, done, presses| {
        done.unwrap();
        assert_eq!((presses, site.stacks()), (1, &[12][..]));
        assert!(site.job().unwrap().owned().contains(&TARGET));
    });
}

/// 评审建议 1（搭房子的硬需求）：侧墙和单格宽的柱子。目标格后面挨着同材质的方块，预览顶面
/// 里侧衬的是那块方块，外侧却是旁边的草地，单看一张画面的里外比较把合法预览当成了“不是
/// 偏白的半透明”。修复前这里在按键前停下。现在拿调高前后的同一批像素来比：合法的照放，
/// 红色的非法预览在同样的地方仍然拒绝。
#[test]
fn repair_a_preview_in_front_of_a_pillar_is_still_told_from_a_red_one() {
    let target = cell(0, 1, 1);
    // 目标格下面垫着一块，后面是两层高的一列。
    let pillar = [cell(0, 0, 1), cell(0, 0, 2), cell(0, 1, 2)];
    let scene = |more: Vec<(Cell, Voxel)>| Plain {
        voxels: pillar.iter().map(|&c| block(c, CLAY)).chain(more).collect(),
        ..plain([110.0, 170.0, 82.0])
    };
    let red = Voxel::Ghost([235.0, 60.0, 50.0], 0.5);
    for (name, preview, fine) in [
        ("合法的白色预览", ghost(target, 0.34).1, true),
        ("红色的非法预览", red, false),
    ] {
        let before = scene(vec![(target, preview)]);
        let after = Plain {
            count: 12,
            ..scene(vec![block(target, CLAY), (cell(0, 2, 1), preview)])
        };
        with_site(
            world_from(&before, &after, Hint::Place, 1),
            |site, board, path| {
                let existing = Cells::from(pillar);
                job_for(site, path, existing.clone(), target);
                let sky = Sky::new(existing, Cells::new(), AT).aligned();
                let step = Fly::Stamp(sky.hand.size, sky.hand.tilt, 1);
                let done = site.fly("build", sky, &[step], 0).map_err(|h| h.why);
                if fine {
                    let sky = done.unwrap_or_else(|e| panic!("{name}: {e}"));
                    assert!(sky.blocks.contains(&target));
                    assert_eq!((pad(board).1, site.stacks()), (1, &[12][..]));
                    assert!(site.job().unwrap().owned().contains(&target));
                } else {
                    let err = done.unwrap_err();
                    assert_eq!(pad(board).1, 0, "{name}: {err}");
                    assert!(!site.job().unwrap().has_pending(), "{name}");
                }
            },
        );
    }
}

/// 评审建议 1：悬在第 2 层时，松开 ZL 量偏航，没按住的预览落在低处，被挡住，量不出来。
/// 原先就此停下，两层以上一块也放不了。现在不推杆、接着做：按住 ZL 后预览调到目标格再量，
/// 偏航超过容差照样在按键前停。
#[test]
fn repair_high_up_a_hidden_loose_preview_does_not_stop_the_build() {
    let (at, target) = (cell(0, 2, 0), cell(0, 2, 1));
    // 目标格下面已经垫了两层；没按住的预览落在这一列后面的地面上。
    let wall = [cell(0, 0, 1), cell(0, 1, 1)];
    for (name, yaw, fine) in [("镜头是正的", 0.0, true), ("镜头偏了 13°", 13.0, false)] {
        let scene = |more: Vec<(Cell, Voxel)>| Plain {
            rise: Hang::Over.height(2),
            voxels: wall.iter().map(|&c| block(c, CLAY)).chain(more).collect(),
            yaw,
            ..plain([110.0, 170.0, 82.0])
        };
        let loose = scene(vec![ghost(cell(0, 0, 2), 0.34)]);
        let before = scene(vec![ghost(target, 0.34)]);
        let after = Plain {
            count: 12,
            ..scene(vec![block(target, CLAY), ghost(cell(0, 3, 1), 0.34)])
        };
        with_site(
            world_seen(&loose, &before, &after, Hint::Place, 0),
            |site, board, path| {
                let existing = Cells::from(wall);
                job_for(site, path, existing.clone(), target);
                let sky = Sky::new(existing, Cells::new(), at).aligned();
                let step = Fly::Stamp(sky.hand.size, sky.hand.tilt, target.y);
                let done = site.fly("build", sky, &[step], 0).map_err(|h| h.why);
                if fine {
                    let sky = done.unwrap_or_else(|e| panic!("{name}: {e}"));
                    assert!(sky.blocks.contains(&target));
                    assert_eq!((pad(board).1, site.stacks()), (1, &[12][..]));
                } else {
                    let err = done.unwrap_err();
                    assert!(err.contains("偏航"), "{name}: {err}");
                    assert_eq!(pad(board).1, 0, "{name}: {err}");
                    assert!(!site.job().unwrap().has_pending(), "{name}");
                }
            },
        );
    }
}

/// 评审必改：屋脊上目标格躲在身后。方块落到后面一格、预览跳到那一块的顶上时，隔着空的目标格
/// 看过去，目标格和它上面都变了，曾被记成已放。按键前预览在目标格还是已经在后面，都不许确认。
#[test]
fn repair_a_block_behind_the_ridge_is_never_booked_as_the_target() {
    block_behind_the_ridge(0, &[(0.35, false), (0.65, false)]);
}

#[test]
fn repair_a_block_behind_a_higher_ridge_is_never_booked_as_the_target() {
    block_behind_the_ridge(1, &[(0.35, false), (0.65, true)]);
}

#[test]
fn repair_a_block_behind_is_never_booked_when_raised_the_most() {
    block_behind_the_ridge(1, &[(0.65, false), (0.7, false)]);
}

#[test]
fn repair_a_block_behind_is_never_booked_when_nudged_from_the_side() {
    block_behind_the_ridge(2, &[(0.45, false), (0.45, true)]);
}

/// 评审必改：悬在门外、墙外时，把角色顶高的是前下方的墙顶、门梁，斜前的门框，脚侧的下沿。
#[test]
fn repair_a_block_behind_is_never_booked_when_raised_by_a_wall_top() {
    block_behind_the_ridge(3, &[(0.45, false), (0.65, false)]);
}

#[test]
fn repair_a_block_behind_is_never_booked_when_raised_by_a_door_frame() {
    block_behind_the_ridge(4, &[(0.35, false), (0.45, false), (0.65, false)]);
}

#[test]
fn repair_a_block_behind_is_never_booked_when_raised_by_a_low_ledge() {
    block_behind_the_ridge(5, &[(0.45, false), (0.65, false)]);
}

/// `which` 选已有的方块，`lifts` 是被顶高多少、镜头之前转正过没有。
fn block_behind_the_ridge(which: usize, lifts: &[(f32, bool)]) {
    let (at, t) = (cell(0, 2, 0), cell(0, 2, 1));
    let (back, over) = (cell(0, 2, 2), cell(0, 3, 2));
    let beside = vec![cell(0, 1, 0), cell(1, 2, 1), cell(0, 1, 2)];
    let below = vec![
        cell(0, 1, 0),
        cell(0, 0, 1),
        cell(0, 1, 1),
        cell(0, 0, 2),
        cell(0, 1, 2),
    ];
    // 脚下没有方块，是蹭着旁边那块被顶高的。
    let nudged = vec![
        cell(1, 2, 0),
        cell(0, 0, 1),
        cell(0, 1, 1),
        cell(0, 0, 2),
        cell(0, 1, 2),
    ];
    // 脚下也没有方块，蹭着的是前下方的墙顶、门框和门梁、脚侧的下沿。
    let plate = (-2..=2)
        .flat_map(|x| (1..=5).map(move |z| cell(x, 1, z)))
        .collect();
    let door = (0..=2)
        .flat_map(|y| [cell(-1, y, 1), cell(1, y, 1)])
        .chain([cell(0, 1, 1), cell(0, 0, 2), cell(0, 1, 2)])
        .collect();
    let edge = vec![
        cell(1, 1, 0),
        cell(0, 0, 1),
        cell(0, 1, 1),
        cell(0, 0, 2),
        cell(0, 1, 2),
    ];
    let old = [beside, below, nudged, plate, door, edge]
        .into_iter()
        .nth(which)
        .unwrap();
    for &(lift, trued) in lifts {
        for first in [t, back] {
            let scene = |more: Vec<(Cell, Voxel)>| Plain {
                rise: Hang::Over.height(2) + lift,
                voxels: old.iter().map(|&c| block(c, SAND)).chain(more).collect(),
                ..plain([110.0, 170.0, 82.0])
            };
            let before = scene(vec![ghost(first, 0.34)]);
            let after = Plain {
                count: 12,
                ..scene(vec![block(back, SAND), ghost(over, 0.34)])
            };
            with_site(world(&before, &after, Hint::Place), |site, board, path| {
                let existing: Cells = old.iter().copied().collect();
                job_for(site, path, existing.clone(), t);
                let sky = Sky::new(existing, Cells::new(), at).aligned();
                site.trued = trued;
                let step = Fly::Stamp(sky.hand.size, sky.hand.tilt, t.y);
                let done = site.fly("build", sky, &[step], 0).map_err(|h| h.why);
                let name = format!(
                    "{} 块，顶高 {lift}，转正过 {trued}，预览在 {first:?}",
                    old.len()
                );
                assert!(done.is_err(), "{name}：记成放好了");
                let job = site.job().unwrap();
                assert!(job.owned().is_empty(), "{name}");
                assert_eq!(job.has_pending(), pad(board).1 == 1, "{name}");
            });
        }
    }
}

/// 评审必改：悬在高处时，镜头偏到 38° 以上读得出却不认，曾与“预览被挡住、量不出”混为一谈而
/// 放行；按住 ZL 之后棱又看不清，偏航按 0 算，于是朝斜前方那一格按下了放置键。
///
/// 一种是本来就偏着，一种是从 34° 校正、头一推转错了方向，还有一种是松开 ZL 时真的看不见
/// 预览：那时没量过偏航，按住之后也量不出，就不许放。
#[test]
fn repair_a_camera_near_45_degrees_up_high_never_presses() {
    let (at, t) = (cell(0, 2, 0), cell(0, 2, 1));
    for (start, rate, x, shown) in [
        (-39.0, 0.0, -1, true),
        (-43.0, 0.0, -1, true),
        (39.0, 0.0, 1, true),
        (34.0, -0.45, 1, true),
        (-40.0, 0.0, -1, false),
    ] {
        let old = [cell(x, 0, 1), cell(x, 1, 1), cell(0, 0, 1), cell(0, 1, 1)];
        let wrong = cell(x, 2, 1);
        let camera = Camera::new(start, if rate == 0.0 { |_| 0.0 } else { |_| -0.45 }, 300);
        let mut drawn = HashMap::<(i32, bool, bool, i32), Arc<Vec<u8>>>::new();
        let seen = camera.clone();
        let world = move |board: &SimLink| {
            let yaw = (seen.yaw(Some(stamp_frame())) * 4.0).round() as i32;
            let (zl, presses) = pad(board);
            let up = if zl && presses == 0 {
                lift(board).clamp(0, 1)
            } else {
                0
            };
            let draw = || {
                let more = if presses > 0 {
                    vec![block(wrong, SAND), ghost(cell(x, 3, 1), 0.34)]
                } else if zl || shown {
                    vec![ghost(wrong, 0.34)]
                } else {
                    vec![]
                };
                Plain {
                    rise: Hang::Over.height(2),
                    voxels: old.iter().map(|&c| block(c, SAND)).chain(more).collect(),
                    yaw: yaw as f32 / 4.0,
                    count: if presses > 0 { 12 } else { 13 },
                    ..plain([110.0, 170.0, 82.0])
                }
                .lifted(up)
                .frame(if zl { Hint::Place } else { Hint::Released })
            };
            let key = (yaw, zl, presses > 0, up);
            drawn.entry(key).or_insert_with(draw).clone()
        };
        with_site(world, |site, board, path| {
            site.pad.tell(camera.log.clone());
            site.memory.target.as_mut().unwrap().latency_ms = 300;
            let existing = Cells::from(old);
            job_for(site, path, existing.clone(), t);
            let sky = Sky::new(existing, Cells::new(), at).aligned();
            let step = Fly::Stamp(sky.hand.size, sky.hand.tilt, t.y);
            let done = site.fly("build", sky, &[step], 0).map_err(|h| h.why);
            let err = done.err().unwrap_or_else(|| panic!("{start}：放下去了"));
            assert_eq!(pad(board).1, 0, "{start}: {err}");
            assert!(err.contains("偏航"), "{start}: {err}");
            // 看得见的当场就停，不留给按住 ZL 之后。
            if shown && x < 0 {
                assert!(err.contains(wire::NEAR_45), "{start}: {err}");
                assert!(!err.contains(crate::run::fly::BLIND), "{start}: {err}");
            }
            let job = site.job().unwrap();
            assert!(!job.has_pending() && job.owned().is_empty(), "{start}");
        });
    }
}

/// 评审必改 3 的第三点：要避开的格子（花草、量到的障碍）原先被当成“账上已有的方块”，
/// 邻格检查不看它们。预览被挤到那样的格子上时，照样得在按键前停。
#[test]
fn repair_preview_over_a_cell_to_avoid_stops_before_the_press() {
    let beside = cell(0, 0, 2);
    // 目标格和后面要避开的格子上各有一个成形的半透明立方体：预览到底在哪一格说不清。
    let before = Scene {
        ground: Ground::Planks,
        yaw: -2.4,
        preview: vec![TARGET, beside],
        ..Scene::default()
    };
    stamp_around(
        &before,
        &before,
        Hint::Place,
        Cells::from([beside]),
        |site, done, presses| {
            let err = done.unwrap_err();
            assert!(err.contains("也有成形的轮廓"), "{err}");
            assert_eq!(presses, 0);
            assert!(!site.job().unwrap().has_pending());
        },
    );
}

/// 实机：起飞后没平移过时身子不在格心，预览与投影横着差出三分之一格。落地续做又是一次起飞：
/// 头一步就是放置的切点在发任何按键之前拒绝；刚起飞就放置也一样。
#[test]
fn stamping_before_squaring_up_sends_no_key() {
    let before = Scene::default();
    for from in [0, 1] {
        with_site(world(&before, &before, Hint::Place), |site, board, path| {
            job(site, path);
            let mut sky = Sky::new(Cells::new(), Cells::new(), AT);
            let steps = [0, 1].map(|y| Fly::Stamp(sky.hand.size, sky.hand.tilt, y));
            if from == 1 {
                sky = sky.aligned();
                sky.apply(steps[0]).unwrap();
            }
            let halt = site.fly("build", sky, &steps, from).unwrap_err();
            assert_eq!((halt.index, &*halt.why), (from, "起飞后还没有对齐整格"));
            assert!(actions(board).is_empty(), "{:?}", actions(board));
            assert!(!site.job().unwrap().has_pending());
        });
    }
}

/// `hover` 的 `turn`：只把右摇杆往左右满推，上下不动，左摇杆和所有按键都不碰，推完归中。
#[test]
fn skewing_the_camera_only_pushes_the_right_stick_sideways() {
    with_site(still(&Scene::default()), |site, board, _| {
        site.skew(300).unwrap();
        site.skew(-40).unwrap();
        let pushes: Vec<i16> = board.with_device(|d| {
            let mut seen = vec![];
            for e in d.trace() {
                match e {
                    Observed::Pad(p) => {
                        assert_eq!((p.keys, p.sticks[0], p.sticks[1].1), ([0, 0], (0, 0), 0));
                        if seen.last() != Some(&p.sticks[1].0) {
                            seen.push(p.sticks[1].0);
                        }
                    }
                    Observed::Dual(c) => assert!(c.key.is_none() && c.stick == (0, 0), "{c:?}"),
                    _ => {}
                }
            }
            seen
        });
        let pushed: Vec<i16> = pushes.into_iter().filter(|&x| x != 0).collect();
        // 先向右、再向左，两次都推满（模拟板按自己的满量程 1500 记）。
        assert_eq!(pushed, [1500, -1500]);
    });
}

/// 到现在为止按住过几段 ZL。
fn holds(board: &SimLink) -> usize {
    board.with_device(|d| {
        let (mut n, mut held) = (0, false);
        for e in d.trace() {
            let now = match e {
                Observed::Pad(p) => p.keys[0] & 32 != 0,
                Observed::Dual(c) => c.key == Some(input_port::sim::Key::Zl),
                _ => continue,
            };
            n += usize::from(now && !held);
            held = now;
        }
        n
    })
}

/// 实机：旗子、走过的宝可梦挡了一下，按键前的核对头一回没过，重新举起预览再看就好了。
/// 还没按过放置键时最多看三回；一直不过就一次也不按。按过放置键之后，认不出放没放下也绝不
/// 再来一回。
#[test]
fn repair_the_check_before_the_press_is_tried_again_but_never_the_press() {
    let before = Scene::default();
    let hazy = Scene {
        preview: vec![],
        ..before.clone()
    };
    let after = placed(&before);
    // 第几段按住 ZL 起看得见预览；按键之后画面变不变；应按几次放置键、按住几段。
    for (clear_from, lands, presses, held) in [
        (1, true, 1, 1),
        (2, true, 1, 2),
        (3, true, 1, 3),
        (4, true, 0, 3),
        (1, false, 1, 1),
    ] {
        let mut good = world(&before, if lands { &after } else { &before }, Hint::Place);
        let blank = hazy.frame(Hint::Place);
        let next = move |board: &SimLink| {
            let (zl, done) = pad(board);
            if zl && done == 0 && holds(board) < clear_from {
                return blank.clone();
            }
            good(board)
        };
        with_site(next, |site, board, path| {
            job(site, path);
            let sky = Sky::new(Cells::new(), Cells::new(), AT).aligned();
            let step = Fly::Stamp(sky.hand.size, sky.hand.tilt, 0);
            let done = site.fly("build", sky, &[step], 0).map_err(|h| h.why);
            let name = format!(
                "第 {clear_from} 段起看得见，放得下 {lands}：{:?}",
                done.as_ref().err()
            );
            assert_eq!(pad(board).1, presses, "{name}");
            assert_eq!(holds(board), held, "{name}");
            assert_eq!(done.is_ok(), lands && presses == 1, "{name}");
            assert_eq!(site.job().unwrap().has_pending(), !lands, "{name}");
        });
    }
}

/// 一张静止的画面，供只需要一个现成工地的用例。
fn still(scene: &Scene) -> impl FnMut(&SimLink) -> Arc<Vec<u8>> + Send + 'static {
    let frame = scene.bytes();
    move |_| frame.clone()
}

/// 放置前连看两张，第二张也要从头核对：预览挪走、变红、切了模式、库存变了，或者只是和
/// 第一张看到的摆法对不上，都不能按键。（评审第 6 条：把第二张的核对、两张的一致性检查
/// 去掉，原有测试照样全过。）
#[test]
fn second_look_before_the_press_is_checked_like_the_first() {
    let good = Scene::default();
    with_site(still(&good), |site, _, _| {
        let (solid, avoid, span) = (Cells::new(), Cells::new(), Span::default());
        let mut run = |second: &Scene| {
            // 头一张、调高一层之后的一张、调回来之后的一张。
            let mut next = feed_as_is(&[good.clone(), good.lifted(1), second.clone()]);
            let mut nudge = |_: &mut Site, _| Ok(());
            let place = Place {
                at: AT,
                hang: Hang::Over,
                cells: &[TARGET],
                solid: &solid,
                avoid: &avoid,
            };
            site.foresee(place, &span, &mut next, &mut nudge)
                .map(|_| ())
        };
        run(&good).unwrap();
        let cases = [
            (
                "预览挪到了右边",
                Scene {
                    preview: vec![cell(1, 0, 1)],
                    ..good.clone()
                },
                "预览",
            ),
            (
                "预览没了",
                Scene {
                    preview: vec![],
                    ..good.clone()
                },
                "预览",
            ),
            (
                "变成了红色",
                Scene {
                    red: true,
                    ..good.clone()
                },
                "预览",
            ),
            (
                "切到了替换模式",
                Scene {
                    hint: Hint::Replace,
                    ..good.clone()
                },
                "放置模式",
            ),
            (
                "库存变了",
                Scene {
                    count: 12,
                    ..good.clone()
                },
                "前态库存不符",
            ),
            (
                "不再拿着方块",
                Scene {
                    hand: false,
                    ..good.clone()
                },
                "手持",
            ),
        ];
        for (name, second, why) in cases {
            let err = run(&second).expect_err(name);
            assert!(err.contains(why), "{name}: {err}");
        }
    });
    // 两张看到的摆法相差多少算一致。第二张只在第一张的摆法附近找，找得到的通常都一致，
    // 这道检查守的是边界，所以直接拿数来试。
    let shot = good.shot();
    let solid = Cells::new();
    let stamp = Stamp {
        body: shot.floater().unwrap(),
        at: AT,
        hang: Hang::Over,
        cells: &[TARGET],
        solid: &solid,
    };
    let fit = stamp.preview(&shot, &Span::default()).unwrap();
    let vary = |yaw: i32, dx: i32, dy: i32, size: f32| Fit {
        yaw: fit.yaw + yaw,
        shift: [fit.shift[0] + dx, fit.shift[1] + dy],
        size: fit.size + size,
        ..fit.clone()
    };
    // 实机上镜头轻轻晃、同一份淡预览两次量到的位置能差十几个像素（邻格相距八十以上）。
    for (yaw, dx, dy, size) in [(5, 16, -16, 0.09), (-5, -16, 16, -0.09), (0, 0, 0, 0.0)] {
        assert!(wire::agree(&fit, &vary(yaw, dx, dy, size)));
    }
    for (yaw, dx, dy, size) in [
        (6, 0, 0, 0.0),
        (0, 17, 0, 0.0),
        (0, 0, -17, 0.0),
        (0, 0, 0, 0.11),
    ] {
        assert!(
            !wire::agree(&fit, &vary(yaw, dx, dy, size)),
            "{yaw} {dx} {dy} {size}"
        );
    }
}

/// 放置后要连续两张都确认、且两张的库存读数相同；扬尘没散时多等几张，最多十二张。
/// （评审第 6 条：改成一张就算、中间断了也算、读数不同也算、只等两张，原有测试照样全过。）
#[test]
fn landing_needs_two_agreeing_looks_in_a_row() {
    let before = Scene::default();
    let after = Scene {
        hint: Hint::Released,
        ..placed(&before)
    };
    // 什么都没变：按键没有生效，或者扬尘还没散。
    let same = Scene {
        hint: Hint::Released,
        ..before.clone()
    };
    with_site(still(&before), |site, _, _| {
        let (solid, span) = (Cells::new(), Span::default());
        let last = before.shot();
        let stamp = Stamp {
            body: last.floater().unwrap(),
            at: AT,
            hang: Hang::Over,
            cells: &[TARGET],
            solid: &solid,
        };
        let away = before.lifted(1).shot();
        let fit = stamp.preview(&last, &span).unwrap();
        let follows = stamp.follows(&fit, &last, &away, &last, &span).unwrap();
        let seen = Seen {
            first: before.shot(),
            away,
            last,
            fit,
            follows,
        };
        let mut run = |frames: &[&Scene]| {
            let frames: Vec<Scene> = frames.iter().map(|&s| s.clone()).collect();
            site.witness(&stamp, &seen, &span, &mut feed_as_is(&frames))
        };
        assert_eq!(run(&[&after, &after]).unwrap().0, [12]);
        // 只有一张看到了方块。
        let err = run(&[&after, &same]).unwrap_err();
        assert!(err.contains("没有出现方块"), "{err}");
        // 隔一张才看到一次，始终没有连着两张。
        let blink: Vec<&Scene> = (0..12)
            .map(|i| if i % 2 == 0 { &after } else { &same })
            .collect();
        assert!(run(&blink).is_err());
        // 每张都看到了方块，但库存读数一张一个样。
        let fewer = Scene {
            count: 11,
            ..after.clone()
        };
        let swing: Vec<&Scene> = (0..12)
            .map(|i| if i % 2 == 0 { &after } else { &fewer })
            .collect();
        let err = run(&swing).unwrap_err();
        assert!(err.contains("库存读数不一致"), "{err}");
        // 扬尘十张之后散了：第十一、十二张确认。再晚一张就不等了。
        let mut dusty = vec![&same; 10];
        dusty.extend([&after, &after]);
        assert_eq!(run(&dusty).unwrap().0, [12]);
        let mut late = vec![&same; 11];
        late.extend([&after, &after]);
        assert!(run(&late).is_err());
        // 方块在、库存也少了，但手上不再拿着方块：画面不是预期的样子。
        let empty = Scene {
            hand: false,
            ..after.clone()
        };
        let err = run(&[&empty]).unwrap_err();
        assert!(err.contains("手持不明"), "{err}");
        // 整个场面横着挪了两个缩略像素：角色动了，按键前的位置不再作数。实机上放下一块后镜头
        // 会轻轻挪不到一个缩略像素（8 像素），那么一点算没动。
        let slid = Scene {
            slide: 16,
            ..after.clone()
        };
        let err = run(&[&slid]).unwrap_err();
        assert!(err.contains("位移"), "{err}");
    });
}

/// 按住 ZL 之前从画面再认一次“一次放几块”：账上是一块，画面上却是四块，就不按键。
/// （评审第 6 条：去掉这项核对，原有测试照样全过。）这里直接走放置这一步，不经过开工时
/// 那一次块数核对，免得停在那里而看不出这一处有没有在把关。
#[test]
fn block_count_on_screen_is_checked_before_zl() {
    let four = Scene {
        shows: 4,
        ..Scene::default()
    };
    with_site(world(&four, &four, Hint::Place), |site, board, path| {
        job(site, path);
        let was = Sky::new(Cells::new(), Cells::new(), AT).aligned();
        let step = Fly::Stamp(was.hand.size, was.hand.tilt, 0);
        let mut sky = was.clone();
        sky.apply(step).unwrap();
        let err = site
            .beat(&was, &sky, step, &mut fly::Beat::default())
            .unwrap_err();
        assert!(err.contains("画面上一次放置的块数与账上不符"), "{err}");
        assert_eq!(pad(board), (false, 0));
        assert!(!site.job().unwrap().has_pending());
    });
}

/// 评审必改 4：`hover` 的 `hold` 按住 ZL 拍一张。等画面的函数最多等一秒，原先一次等到
/// “快松开的时候”，按 1300 毫秒以上必报视频中断；按得短时又在拍到之后立刻松开，比说好的
/// 时长早了三百毫秒。现在整段时长都按着，拍到的是按住期间的画面。
#[test]
fn hold_keeps_zl_down_for_the_whole_time_and_shoots_meanwhile() {
    let scene = Scene::default();
    with_site(world(&scene, &scene, Hint::Place), |site, board, _| {
        for ms in [1500, 600, 1000, 3000] {
            // 另起一个线程盯着模拟板，量 ZL 实际按了多久。
            let (stop, seen) = (Arc::new(AtomicBool::new(false)), board.clone());
            let watch = {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    let (mut first, mut last) = (None, None);
                    while !stop.load(Ordering::Relaxed) {
                        if pad(&seen).0 {
                            first.get_or_insert_with(Instant::now);
                            last = Some(Instant::now());
                        }
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    first
                        .zip(last)
                        .map_or(0, |(a, b)| (b - a).as_millis() as u64)
                })
            };
            let shot = site.hold_look(ms);
            stop.store(true, Ordering::Relaxed);
            let held = watch.join().unwrap();
            let shot = shot.unwrap_or_else(|e| panic!("{ms}: {e}"));
            assert!(
                held + 120 >= ms && held <= ms + 400,
                "{ms}: 实际按了 {held}"
            );
            // 拍到的是按住 ZL 时的提示行。
            assert!(site.memory.places(&shot), "{ms}");
            assert_eq!(pad(board), (false, 0), "{ms}");
        }
    });
}

/// 只供采集的 `peek`：只按 ZL，按住时点十字键的上、下各一下，别的键和摇杆一概不碰，最后
/// 松开；三张画面存下来，并回报预览跟着动的读数。空手时连 ZL 也不按。
#[test]
fn peek_only_taps_the_dpad_while_holding_zl() {
    let scene = Scene::default();
    let name = format!("peek-{}", std::process::id());
    with_site(world(&scene, &scene, Hint::Place), |site, board, _| {
        let said = site.peek(AT, Hang::Over, &name).unwrap();
        assert!(said.contains("调高一层目标格变了"), "{said}");
        let (mut taps, mut down) = ([0; 2], [false; 2]);
        board.with_device(|d| {
            for e in d.trace() {
                match e {
                    Observed::Dual(c) => {
                        let fine = matches!(c.key, None | Some(input_port::sim::Key::Zl));
                        assert!(fine && c.stick == (0, 0), "{c:?}");
                        down = [false; 2];
                    }
                    Observed::Pad(p) => {
                        // 十字键只在按住 ZL（32）时点：上是 8，下是 1。
                        assert_eq!((p.keys[0] & !(8 | 1), p.keys[1]), (32, 0), "{p:?}");
                        assert_eq!(p.sticks, [(0, 0); 2], "{p:?}");
                        let now = [p.keys[0] & 8 != 0, p.keys[0] & 1 != 0];
                        for i in 0..2 {
                            taps[i] += usize::from(now[i] && !down[i]);
                        }
                        down = now;
                    }
                    _ => {}
                }
            }
        });
        assert_eq!(taps, [1, 1]);
        assert_eq!(pad(board), (false, 0));
        for tag in ["a", "b", "c"] {
            let file = std::env::temp_dir().join(format!("{name}-{tag}.jpg"));
            assert!(file.exists(), "{file:?}");
            std::fs::remove_file(file).unwrap();
        }
    });
    let empty = Scene {
        hand: false,
        ..Scene::default()
    };
    with_site(world(&empty, &empty, Hint::Place), |site, board, _| {
        let err = site.peek(AT, Hang::Over, &name).unwrap_err();
        assert!(err.contains("不按 ZL"), "{err}");
        board.with_device(|d| {
            for e in d.trace() {
                match e {
                    Observed::Dual(c) => assert_eq!(c.key, None, "{c:?}"),
                    Observed::Pad(p) => panic!("{p:?}"),
                    _ => {}
                }
            }
        });
    });
}
