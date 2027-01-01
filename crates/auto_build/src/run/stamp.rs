//! 飘浮放置的端到端离线测试：合成的俯视场面随模拟手柄的按键切换，
//! 走正式的采集、识别、按键与记录链路。
use super::*;
use crate::{
    air::{Fly, Hang, Sky},
    record::{Cells, Header, Record, Step as Entry},
    rig::offline::{actions, with_site},
    wire::{
        plain::{Plain, Voxel},
        tests::{
            AT, CLAY, Ground, Hint, Picture, SAND, STONE, Scene, TARGET, block, cell, ghost, plain,
        },
    },
};
use input_port::sim::{Observed, SimLink};
use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Arc, Mutex,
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

/// 按下 ZL+A 之前是 `before`，之后是 `after`；按住 ZL 时提示行是 `held`，松开时显示块数。
fn world(
    before: &impl Picture,
    after: &impl Picture,
    held: Hint,
) -> impl FnMut(&SimLink) -> Arc<Vec<u8>> + Send + 'static {
    let frames = [
        before.frame(Hint::Released),
        before.frame(held),
        after.frame(Hint::Released),
        after.frame(held),
    ];
    move |board| {
        let (zl, presses) = pad(board);
        frames[usize::from(zl) + 2 * usize::from(presses > 0)].clone()
    }
}

fn job(site: &mut Site, path: &Path) {
    site.job = Some(
        Record::start(
            Record::new_file(path).unwrap(),
            Header {
                binding: Default::default(),
                existing: Cells::new(),
                stock: vec![13],
                build: vec![Entry {
                    phase: "build".into(),
                    index: 0,
                    pose: Default::default(),
                    motion: Default::default(),
                    cells: Cells::from([TARGET]),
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
fn stamp(
    before: &impl Picture,
    after: &impl Picture,
    held: Hint,
    check: impl FnOnce(&mut Site, Result<Sky, String>, usize),
) {
    stamp_around(before, after, held, Cells::new(), check);
}

/// 同 [`stamp`]，另给场地上要避开的格子。
fn stamp_around(
    before: &impl Picture,
    after: &impl Picture,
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

/// 模拟板上右摇杆现在往右推了几成，往左为负。
fn right_x(board: &SimLink) -> f32 {
    board.with_device(|d| {
        d.trace()
            .iter()
            .rev()
            .find_map(|e| match e {
                Observed::Pad(p) => Some((f32::from(p.sticks[1].0) / 1000.0).clamp(-1.0, 1.0)),
                Observed::Dual(_) => Some(0.0),
                _ => None,
            })
            .unwrap_or(0.0)
    })
}

/// 收尾时让累计偏航的线程停下。
struct Watch(Arc<AtomicBool>);
impl Drop for Watch {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// 会转的镜头：右摇杆往右满推时，偏航每毫秒变 `rate` 度（实机约 0.08），推得浅就慢；
/// 画面按当时的偏航现画。另起一个线程每两毫秒看一次模拟板，把推杆的时长累计成偏航。
/// 按过 ZL+A 之后目标格变成方块。返回画面来源和当前偏航。
fn turning(
    before: &Scene,
    start: f32,
    rate: impl Fn(usize) -> f32 + Send + 'static,
) -> (
    impl FnMut(&SimLink) -> Arc<Vec<u8>> + Send + 'static,
    Arc<Mutex<f32>>,
) {
    let yaw = Arc::new(Mutex::new(start));
    let (shared, before) = (yaw.clone(), before.clone());
    let mut rate = Some(rate);
    let mut watch = None::<Watch>;
    let mut drawn = HashMap::<(i32, bool, bool), Arc<Vec<u8>>>::new();
    let mut last = None::<Arc<Vec<u8>>>;
    let next = move |board: &SimLink| {
        if watch.is_none() {
            let stop = Arc::new(AtomicBool::new(false));
            watch = Some(Watch(stop.clone()));
            let (board, yaw, rate) = (board.clone(), yaw.clone(), rate.take().unwrap());
            std::thread::spawn(move || {
                // 第几次推杆：松开又推下算新的一次。
                let (mut then, mut pushes, mut pushing) = (Instant::now(), 0, false);
                while !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(2));
                    let (x, now) = (right_x(&board), Instant::now());
                    if x != 0.0 {
                        pushes += usize::from(!pushing);
                        let ms = now.duration_since(then).as_secs_f32() * 1000.0;
                        *yaw.lock().unwrap() += rate(pushes) * x * ms;
                    }
                    (pushing, then) = (x != 0.0, now);
                }
            });
        }
        // 镜头还在转的时候不画新画面。
        if right_x(board) != 0.0
            && let Some(frame) = &last
        {
            return frame.clone();
        }
        let (zl, presses) = pad(board);
        let key = ((*yaw.lock().unwrap() * 4.0).round() as i32, zl, presses > 0);
        let frame = drawn
            .entry(key)
            .or_insert_with(|| {
                Scene {
                    yaw: key.0 as f32 / 4.0,
                    hint: if zl { Hint::Place } else { Hint::Released },
                    ..if key.2 {
                        placed(&before)
                    } else {
                        before.clone()
                    }
                }
                .bytes()
            })
            .clone();
        last = Some(frame.clone());
        frame
    };
    (next, shared)
}

/// 右摇杆往左右各推过几次（松开又推下算一次）。
fn turns(board: &SimLink) -> usize {
    board.with_device(|d| {
        let (mut n, mut pushing) = (0, false);
        for e in d.trace() {
            let now = match e {
                Observed::Pad(p) => p.sticks[1].0 != 0,
                Observed::Dual(_) => false,
                _ => continue,
            };
            n += usize::from(now && !pushing);
            pushing = now;
        }
        n
    })
}

/// 第几次推杆时，向右满推一毫秒镜头转几度。
type Rate = fn(usize) -> f32;
/// 转不正的一例：名字、场面、起始偏航、镜头的响应、该报什么、推了几次杆。
type Stuck = (
    &'static str,
    Scene,
    f32,
    Rate,
    &'static str,
    std::ops::RangeInclusive<usize>,
);

/// 实机发现：按标准流程起飞后镜头偏航十几度，按住 ZL 不会把镜头转正，5° 的容差永远过不了，
/// 一块也放不下去。程序须自己把镜头转正：量偏航、推右摇杆、再量，对正之后才放。
/// 镜头转得快慢、往哪边转都不写死，由第一次试探量出来。
#[test]
fn repair_camera_yaw_is_corrected_before_the_stamp() {
    // 起始偏航、右推每毫秒转几度：实机的样子、慢一半、快一倍、方向相反、每次快慢不一。
    let cases: [(f32, Rate); 6] = [
        (16.0, |_| 0.08),
        (-14.0, |_| 0.08),
        (16.0, |_| 0.04),
        (12.0, |_| 0.16),
        (16.0, |_| -0.08),
        (20.0, |n| [0.1, 0.07, 0.09, 0.06][n % 4]),
    ];
    for (start, rate) in cases {
        let before = Scene::default();
        let (next, yaw) = turning(&before, start, rate);
        with_site(next, |site, board, path| {
            job(site, path);
            let sky = Sky::new(Cells::new(), Cells::new(), AT).aligned();
            let step = Fly::Stamp(sky.hand.size, sky.hand.tilt, 0);
            let sky = site
                .fly("build", sky, &[step], 0)
                .unwrap_or_else(|h| panic!("{start}° {}：{}", rate(1), h.why));
            let (end, pushes) = (*yaw.lock().unwrap(), turns(board));
            assert!(end.abs() <= 5.0, "{start}°：停在 {end}°");
            assert!((1..=6).contains(&pushes), "{start}°：推了 {pushes} 次");
            assert!(sky.blocks.contains(&TARGET));
            assert_eq!(pad(board).1, 1);
            assert_eq!(site.stacks(), [12]);
            assert!(!site.job().unwrap().has_pending());
        });
    }
}

/// 镜头本来就正：不推右摇杆，照常放下。
#[test]
fn camera_already_square_is_left_alone() {
    for start in [0.0, 2.0, -2.5] {
        let before = Scene::default();
        let (next, yaw) = turning(&before, start, |_| 0.08);
        with_site(next, |site, board, path| {
            job(site, path);
            let sky = Sky::new(Cells::new(), Cells::new(), AT).aligned();
            let step = Fly::Stamp(sky.hand.size, sky.hand.tilt, 0);
            site.fly("build", sky, &[step], 0)
                .unwrap_or_else(|h| panic!("{start}°：{}", h.why));
            assert_eq!(turns(board), 0, "{start}°");
            assert_eq!(*yaw.lock().unwrap(), start);
            assert_eq!(pad(board).1, 1);
        });
    }
}

/// 转不正就停：不按放置键，账本里没有待确认的放置；停在能垂直落地的地方，按可控停机收工。
#[test]
fn camera_that_will_not_square_stops_before_the_press() {
    let clear = Scene::default();
    // 面前什么立方体都没有：量不出偏航，一次也不推。
    let bare = Scene {
        preview: vec![],
        ..clear.clone()
    };
    let cases: [Stuck; 4] = [
        (
            "摇杆没有反应",
            clear.clone(),
            16.0,
            |_| 0.0,
            "没有转",
            2..=2,
        ),
        (
            "越推越偏：每次都朝偏的一边转",
            clear.clone(),
            10.0,
            |n| if n % 2 == 1 { -0.1 } else { 0.1 },
            "校正",
            2..=6,
        ),
        (
            "转得太猛，试探的一推就转过了四十度，分不清格子朝哪边",
            clear.clone(),
            16.0,
            |_| 0.9,
            "量不出镜头偏航",
            1..=1,
        ),
        ("量不出偏航", bare, 16.0, |_| 0.08, "量不出镜头偏航", 0..=0),
    ];
    for (name, before, start, rate, why, pushes) in cases {
        let (next, _) = turning(&before, start, rate);
        with_site(next, |site, board, path| {
            job(site, path);
            let sky = Sky::new(Cells::new(), Cells::new(), AT).aligned();
            let step = Fly::Stamp(sky.hand.size, sky.hand.tilt, 0);
            let halt = site.fly("build", sky, &[step], 0).unwrap_err();
            assert!(halt.why.contains(why), "{name}: {}", halt.why);
            assert!(pushes.contains(&turns(board)), "{name}: {}", turns(board));
            assert_eq!(pad(board).1, 0, "{name}");
            assert_eq!(site.stacks(), [13], "{name}");
            let job = site.job().unwrap();
            assert!(!job.has_pending() && job.owned().is_empty(), "{name}");
            // 推过杆之后停下的，都按可控停机处理，收工时解除变身。
            if turns(board) > 0 {
                assert!(site.controlled, "{name}");
            }
        });
    }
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
        let (solid, span) = (Cells::new(), Span::default());
        let mut run = |second: &Scene| {
            let mut next = feed_as_is(&[good.clone(), second.clone()]);
            site.foresee(AT, Hang::Over, &[TARGET], &solid, &span, &mut next)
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
    for (yaw, dx, dy, size) in [(2, 8, -8, 0.06), (-2, -8, 8, -0.06), (0, 0, 0, 0.0)] {
        assert!(wire::agree(&fit, &vary(yaw, dx, dy, size)));
    }
    for (yaw, dx, dy, size) in [
        (3, 0, 0, 0.0),
        (0, 9, 0, 0.0),
        (0, 0, -9, 0.0),
        (0, 0, 0, 0.09),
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
        let fit = stamp.preview(&last, &span).unwrap();
        let mut run = |frames: &[&Scene]| {
            let frames: Vec<Scene> = frames.iter().map(|&s| s.clone()).collect();
            site.witness(&stamp, &fit, &last, &span, &mut feed_as_is(&frames))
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
        // 整个场面横着挪了几个像素：角色动了，按键前的位置不再作数。
        let slid = Scene {
            slide: 8,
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
