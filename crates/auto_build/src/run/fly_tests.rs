//! 悬停、升降、平移核对里按实机放宽过的几处：各有一个放宽前会误停的场面，和一个真错了仍要拦下的。
use super::*;
use crate::{
    air::perch,
    plan::Cell,
    record::Cells,
    rig::offline::{actions, with_site},
    target::tests::{Canvas, base, bytes, power},
};
use input_port::sim::SimLink;
use std::sync::Arc;

/// 有纹理的地面挪了 `(dx, dy)` 像素，角色横着偏了 `sway` 像素。
fn meadow(dx: i32, dy: i32, sway: i32) -> Canvas {
    let mut c = base(13, 1);
    c.fill(900, 500, 360, 240, [80; 3]);
    for i in 0..90 {
        let (x, y) = (80 + i * i * 53 % 1700 + dx, 80 + i * 97 % 640 + dy);
        if (820..1300).contains(&x) && y > 380 {
            continue;
        }
        let shade = (40 + i * 37 % 150) as u8;
        c.fill(x as u32, y as u32, 70, 50, [shade; 3]);
    }
    c.fill((1000 + sway) as u32, 560, 160, 110, [218, 190, 213]);
    for x in [1000, 1130] {
        c.fill((x + sway) as u32, 670, 30, 30, [110, 180, 220]);
    }
    c
}

/// 按过升降键没有。
fn climbing(board: &SimLink) -> bool {
    actions(board).iter().any(|k| ["lift", "other"].contains(k))
}

/// 实机：起飞后头一次横移是归到下一格的格心，走的不是整一格。方向反了、没动、走了两格、
/// 斜着走的都不算；前后走时分不清归中还是走错，一律不认。
#[test]
fn coming_to_the_centre_is_a_sideways_half_to_one_and_a_half() {
    let body = [(120, 66), (121, 66)];
    for (dir, sign) in [(Dir::Right, -1), (Dir::Left, 1)] {
        for along in [13, 16, 26, 38] {
            let seen = centred(dir, [body[0]; 2], (sign * along, 0));
            assert_eq!(seen, Some(along), "{dir:?} {along}");
        }
        for (along, dy) in [
            (0, 0),
            (12, 0),
            (40, 0),
            (52, 0),
            (-16, 0),
            (-26, 0),
            (26, 13),
        ] {
            let seen = centred(dir, [body[0]; 2], (sign * along, dy));
            assert_eq!(seen, None, "{dir:?} {along} {dy}");
        }
    }
    // 镜头没跟上、角色自己在画面里挪了，也要算进去。
    assert_eq!(
        centred(Dir::Right, [(110, 66), (120, 66)], (-6, 0)),
        Some(16)
    );
    for dir in [Dir::Away, Dir::Toward] {
        assert_eq!(centred(dir, body, (0, 26)), None);
        assert_eq!(centred(dir, body, (26, 0)), None);
    }
}

/// 实机：云影飘过时画面一直在变，量偏航的读数攒一张作废一张，永远凑不够。镜头没动就接着攒；
/// 镜头真的转了，先前的仍要全部作废。
#[test]
fn drifting_shade_does_not_void_the_readings_but_a_turn_does() {
    let shade = |n: u32, dx: i32| {
        let mut c = meadow(dx, 0, 0);
        c.fill(200 + n * 160, 60, 420, 300, [30 + 20 * n as u8; 3]);
        c.shot().thumb()
    };
    let (a, b) = (shade(0, 0), shade(1, 0));
    assert!(!settled_step(&a, &b), "这两张要真的变得够多");
    let mut steady = Steady::default();
    let seen: Vec<_> = (0..READS as u32)
        .map(|n| steady.see(Ok(1.0), shade(n % 3, 0)))
        .collect();
    assert_eq!(seen[READS - 1], Some(1.0), "{}", steady.why);
    let mut steady = Steady::default();
    for n in 0..READS as u32 {
        // 每张都比上一张多转了一点。
        let seen = steady.see(Ok(1.0), shade(n % 3, 40 * n as i32));
        assert_eq!(seen, None, "第 {n} 张");
    }
}

/// 实机：旗子飘到角色身前，角色的位置一直跳，悬停两秒也“没停稳”。背景同开头那张比没动就算停稳；
/// 角色在跳、背景又在慢慢挪（相邻两张看不出来）的，仍然不算。
#[test]
fn a_flag_over_the_body_is_not_a_drift() {
    for drift in [0, 1] {
        let mut n = 0;
        with_site(
            move |_| {
                n += 1;
                bytes(meadow(drift * n, 0, 32 * (n % 2)))
            },
            |site, board, _| {
                let done = site.settle();
                assert_eq!(done.is_ok(), drift == 0, "{drift} {done:?}");
                assert!(actions(board).is_empty());
            },
        );
    }
}

/// 实机夜里反差低，升降途中个别画面量不出位移：接着看下一张，走了多少照样量得出。这里
/// 一直到升完之后一两张才看得清（按下后 800 毫秒起算到头，到头后最多再看五张）。
/// 到头了还一直量不出就停。
#[test]
fn a_dim_picture_while_climbing_is_skipped_not_trusted() {
    for clears in [true, false] {
        let (dim, before, after) = (
            bytes(base(13, 1)),
            bytes(meadow(0, 0, 0)),
            bytes(meadow(0, 80, 0)),
        );
        let mut pressed = None::<Instant>;
        with_site(
            move |board| {
                if pressed.is_none() && climbing(board) {
                    pressed = Some(Instant::now());
                }
                let pic: &Arc<Vec<u8>> = match pressed {
                    None => &before,
                    Some(at) if !clears || at.elapsed().as_millis() < 850 => &dim,
                    Some(_) => &after,
                };
                pic.clone()
            },
            |site, _, _| {
                let done = site.lift(300);
                if clears {
                    assert_eq!(done, Ok((0, 10)));
                } else {
                    assert!(done.unwrap_err().contains("升降位移不明"));
                }
            },
        );
    }
}

/// 实机：“压到底、不抬”写成抬 0 毫秒，控制板不收时长为 0 的动作，开工就停。
#[test]
fn pitching_all_the_way_down_needs_no_second_push() {
    let frame = bytes(meadow(0, 0, 0));
    with_site(
        move |_| frame.clone(),
        |site, board, _| {
            site.pitch(0).unwrap();
            let pushes = board.with_device(|d| {
                let pads = d.trace().iter().filter_map(|e| match e {
                    input_port::sim::Observed::Pad(p) => Some(p.sticks[1].1),
                    _ => None,
                });
                pads.filter(|&y| y != 0).collect::<Vec<_>>()
            });
            assert!(
                !pushes.is_empty() && pushes.iter().all(|&y| y < 0),
                "{pushes:?}"
            );
        },
    );
}

/// 从方块顶上起飞，降到底就贴着顶面，比平移过来悬停低半层：先补升一点，而且这段时间出了事
/// 不自动落地。站在空地上起飞的不补。
#[test]
fn taking_off_from_a_block_adds_half_a_layer() {
    let have = Cells::from([Cell { x: 0, y: 0, z: 0 }]);
    for start in [(0, 0), (0, -1)] {
        let mut c = meadow(0, 0, 0);
        power(&mut c, 61);
        let frame = bytes(c);
        with_site(
            move |_| frame.clone(),
            |site, board, _| {
                let sky = Sky::new(have.clone(), Cells::new(), perch(&have, start));
                let perched = sky.perched();
                assert_eq!(perched, start == (0, 0));
                site.fly("build", sky, &[], 0).map_err(|h| h.why).unwrap();
                assert_eq!(climbing(board), perched);
                assert_eq!(site.open, !perched);
            },
        );
    }
}
