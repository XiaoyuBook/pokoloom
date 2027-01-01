//! 飘浮放置的端到端离线测试：合成的俯视场面随模拟手柄的按键切换，
//! 走正式的采集、识别、按键与记录链路。
use super::*;
use crate::{
    air::{Fly, Sky},
    record::{Cells, Header, Record, Step as Entry},
    rig::offline::with_site,
    wire::tests::{AT, Ground, Hint, Scene, TARGET, cell},
};
use input_port::sim::{Observed, SimLink};
use std::{path::Path, sync::Arc};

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
    before: &Scene,
    after: &Scene,
    held: Hint,
) -> impl FnMut(&SimLink) -> Arc<Vec<u8>> + Send + 'static {
    let frames = [
        (before, Hint::Released),
        (before, held),
        (after, Hint::Released),
        (after, held),
    ]
    .map(|(scene, hint)| {
        Scene {
            hint,
            ..scene.clone()
        }
        .bytes()
    });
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
    before: &Scene,
    after: &Scene,
    held: Hint,
    check: impl FnOnce(&mut Site, Result<Sky, String>, usize),
) {
    with_site(world(before, after, held), |site, board, path| {
        job(site, path);
        let sky = Sky::new(Cells::new(), Cells::new(), AT);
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
            "邻格",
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
