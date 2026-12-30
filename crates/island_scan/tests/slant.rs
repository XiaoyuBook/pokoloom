//! 斜着拍时花样逐格重复，和只读一小片时整批可不可用的判断。
//! 性质：标为看清的格，高度必须对；读哪一片都不改变任何一格的读数，也不改变整批可不可用。

use island_scan::{
    fit::{Area, Fit, Frame, solve},
    lens::Lens,
    read::{Reading, Trust, read_even_if, read_part},
    synth::World,
};

const LENS: Lens = Lens {
    focal: 1293.6,
    pitch: 0.7639,
    height: 9.0,
    yaw: 0.0,
};
const BODY: f64 = 5.0;

/// 整片同高的草地，三列 24 张，镜头朝南斜着拍。
fn shots(rise: i32, tiled: bool) -> (Vec<Frame>, Fit) {
    let mut world = World::flat(-30, -30, 70, 80);
    world.height.fill(rise);
    world.tiled = tiled;
    let mut frames = vec![];
    for x in [-1, 3, 7] {
        for k in 0..8 {
            let z = 1 + 2 * k;
            let at = (f64::from(x), f64::from(z));
            let photo = world.shoot(
                &LENS,
                (at.0, at.1 - 4.77),
                Some((at.0, at.1, BODY)),
                (640, 360),
            );
            frames.push(Frame::new(photo, (x, z)).expect("角色在画面里"));
        }
    }
    let fit = solve(&frames, Some((LENS, BODY))).unwrap();
    (frames, fit)
}

/// 看清的格里读对、读错各几格。
fn tally(reading: &Reading, rise: i32) -> (usize, usize) {
    let seen = reading
        .columns
        .iter()
        .flatten()
        .filter(|c| c.trust == Trust::Seen);
    let right = seen.clone().filter(|c| c.height == rise).count();
    (right, seen.count() - right)
}

const PATCH: Area = Area {
    x0: -4,
    z0: 11,
    width: 14,
    depth: 4,
};

#[test]
fn raised_repeating_grass_is_never_misread_from_a_slant() {
    let mut bad = vec![];
    for rise in [2, 3, 4] {
        let (frames, fit) = shots(rise, true);
        let (right, wrong) = tally(&read_even_if(&frames, &fit, PATCH, true), rise);
        eprintln!("重复，抬高 {rise}：对 {right}，错 {wrong}");
        if wrong > 0 {
            bad.push((rise, right, wrong));
        }
    }
    assert!(bad.is_empty(), "（抬高，对，错）：{bad:?}");
}

#[test]
fn grass_that_does_not_repeat_is_still_read_from_a_slant() {
    let (frames, fit) = shots(0, false);
    let (right, wrong) = tally(&read_even_if(&frames, &fit, PATCH, true), 0);
    eprintln!("不重复：对 {right}，错 {wrong}");
    assert!(right >= 40 && wrong == 0, "对 {right}，错 {wrong}");
}

#[test]
fn reading_a_smaller_area_changes_neither_the_cells_nor_the_verdict() {
    let (frames, fit) = shots(0, false);
    // 两个格数按整片算，只读一小片时也得跟整片的一样。
    let whole = Area {
        x0: -8,
        z0: 6,
        width: 22,
        depth: 12,
    };
    let all = read_even_if(&frames, &fit, whole, true);
    let part = read_part(&frames, &fit, whole, PATCH, true);
    assert_eq!(
        (part.sound, part.looked, part.clear),
        (all.sound, all.looked, all.clear)
    );
    for (x, z) in PATCH.cells() {
        assert_eq!(part.at(x, z), all.at(x, z), "({x},{z})");
    }
}
