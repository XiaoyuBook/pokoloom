//! 细调遇到逐格重复的花样：停的位置有零点一格以内的误差时，换几组误差都不能读错，也不能读不出来。
//! 只试一组误差不够：有的做法在那一组上碰巧读得多，换一组就把整片草地读错。

use island_scan::{
    fit::{Area, Frame, solve},
    lens::Lens,
    read::{Trust, read_even_if},
    stereo::tune,
    synth::World,
};

const BODY: f64 = 5.0;
const DOWN: Lens = Lens {
    focal: 1330.0,
    pitch: std::f64::consts::FRAC_PI_2,
    height: 11.0,
    yaw: 0.0,
};
const AREA: Area = Area {
    x0: -8,
    z0: -3,
    width: 20,
    depth: 20,
};

/// 两列、每两格一张，停的位置按第 `set` 组误差偏开；细调后读，返回读对、读错的格数。
fn tuned(rise: i32, set: usize) -> (usize, usize) {
    let mut world = World::flat(-40, -40, 90, 100);
    world.height.fill(rise);
    world.tiled = true;
    let off = |n: usize, by: usize| (((n + set * 13) * by % 11) as f64 / 5.0 - 1.0) * 0.1;
    let mut frames = vec![];
    for x in [-1, 3] {
        for k in 0..6 {
            let z = 1 + 2 * k;
            let n = 8 + frames.len();
            let at = (f64::from(x) + off(n, 7919), f64::from(z) + off(n, 104_729));
            let body = Some((at.0, at.1, BODY));
            let photo = world.shoot(&DOWN, (at.0, at.1 - 0.65), body, (640, 360));
            frames.push(Frame::new(photo, (x, z)).unwrap());
        }
    }
    let fit = solve(&frames, Some((DOWN, BODY))).unwrap();
    let fit = tune(&frames, &fit, &AREA, &[]).fit;
    let reading = read_even_if(&frames, &fit, AREA, true);
    let (mut right, mut wrong) = (0, 0);
    for (x, z) in AREA.cells() {
        match reading.at(x, z).filter(|c| c.trust == Trust::Seen) {
            Some(c) if c.height == rise => right += 1,
            Some(_) => wrong += 1,
            None => {}
        }
    }
    println!("误差第 {set} 组，地面 {rise:+}：对 {right}，错 {wrong}");
    (right, wrong)
}

#[test]
fn flat_repeating_grass_is_read_after_tuning_whatever_the_stop_errors() {
    let all: Vec<_> = (1..=4).map(|set| tuned(0, set)).collect();
    assert!(
        all.iter().all(|&(right, wrong)| right >= 60 && wrong == 0),
        "{all:?}"
    );
}

#[test]
fn raised_repeating_grass_is_not_misread_after_tuning_whatever_the_stop_errors() {
    let all: Vec<_> = (1..=2)
        .flat_map(|set| [2, 3].map(|rise| tuned(rise, set)))
        .collect();
    assert!(all.iter().all(|&(_, wrong)| wrong == 0), "{all:?}");
}
