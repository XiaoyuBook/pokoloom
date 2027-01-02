//! 用程序画出的点阵数字和色块核对读数逻辑，不含任何游戏画面。

use auto_build::sight::{HEIGHT, Memory, Shot, WIDTH};
mod support;
use support::*;
fn read(memory: &Memory, canvas: Canvas) -> Option<u32> {
    memory.read(&canvas.shot().count_glyphs(SLOT))
}

#[test]
fn every_count_is_read_exactly_even_when_shifted_or_thin() {
    let memory = taught();
    for n in 1..=99 {
        for (shift, t) in [(0, 3), (1, 3), (0, 2)] {
            let seen = read(&memory, Canvas::new().count(n, shift, t));
            assert_eq!(seen, Some(n), "偏移 {shift}、点高 {t}");
        }
    }
}

/// 反例：图标描边从左侧伸进十位的范围，曾使“19”读不出来。
#[test]
fn outline_reaching_in_from_the_side_is_ignored() {
    let memory = taught();
    for n in [4, 19, 40] {
        let mut canvas = Canvas::new().count(n, 0, 3);
        let x = 480 + 107 * SLOT + 7;
        canvas.fill(x, 960, 2, 34, INK);
        canvas.fill(x, 975, 3, 2, INK);
        assert_eq!(read(&memory, canvas), Some(n));
    }
}

#[test]
fn unknown_or_missing_digits_are_not_guessed() {
    assert_eq!(
        read(&Memory::default(), Canvas::new().count(45, 0, 3)),
        None
    );
    assert_eq!(read(&taught(), Canvas::new()), None);
}

#[test]
fn teaching_refuses_a_count_that_contradicts_what_is_known() {
    let mut memory = taught();
    let shot = Canvas::new().count(45, 0, 3).shot();
    assert!(!memory.teach(&shot.count_glyphs(SLOT), 44));
    assert!(memory.teach(&shot.count_glyphs(SLOT), 45));
}

/// 反例：碎岩、放置的动作没做完时提示行不显示，此时按键会被忽略。
#[test]
fn idle_hint_needs_the_lettering_not_just_brightness() {
    let hint = |canvas: &mut Canvas| {
        for i in 0..12 {
            canvas.fill(760 + 30 * i, 1030, 4, 20, [255; 3]);
        }
    };
    let dark = |level: u8| {
        let mut canvas = Canvas::new();
        canvas.fill(700, 1010, 520, 60, [level; 3]);
        canvas
    };
    let mut shown = dark(90);
    hint(&mut shown);
    let mut memory = Memory::default();
    let shown = shown.shot().hint_text();
    assert_eq!(memory.shows("idle", &shown), None);
    memory.learn_text("idle", shown.clone());
    assert_eq!(memory.shows("idle", &shown), Some(true));
    assert_eq!(
        memory.shows("idle", &dark(90).shot().hint_text()),
        Some(false)
    );
    // 整片发亮（对话气泡）不算。
    assert_eq!(
        memory.shows("idle", &dark(250).shot().hint_text()),
        Some(false)
    );
}

#[test]
fn change_counts_area_not_noise() {
    let still = Canvas::new().shot().thumb();
    assert_eq!(still.change(&still), 0.0);
    let mut drops = Canvas::new();
    for i in 0..10 {
        drops.fill(600 + 70 * i, 500, 8, 8, INK);
    }
    assert!(drops.shot().thumb().change(&still) < 1.0);
    let mut block = Canvas::new();
    block.fill(800, 450, 300, 300, INK);
    assert!(block.shot().thumb().change(&still) > 10.0);
}

/// 反例：走动只改变很少画面时，“变化面积”会把旁边的伙伴误当成走动。
#[test]
fn shift_follows_the_ground_and_ignores_a_companion() {
    let scene = |dx: u32, companion: bool| {
        let mut canvas = Canvas::new();
        for i in 0..60u32 {
            let shade = 40 + (i * 37 % 150) as u8;
            canvas.fill(
                300 + i * 211 % 1300 - dx,
                100 + i * 97 % 700,
                60,
                40,
                [shade; 3],
            );
        }
        if companion {
            canvas.fill(800, 300, 300, 260, [250, 140, 30]);
        }
        canvas.shot().thumb()
    };
    let start = scene(0, false);
    assert_eq!(scene(0, true).shift(&start), Some((0, 0)));
    assert_eq!(scene(160, false).shift(&start), Some((-20, 0)));
    assert_eq!(scene(160, true).shift(&start), Some((-20, 0)));
}

/// 反例：只认黄色时，黄色用完会被当成没有能量。
#[test]
fn blue_energy_is_seen_after_yellow_runs_out() {
    let arc = |part: f32, color: [u8; 3]| {
        let mut canvas = Canvas::new();
        for i in 0..=(102.0 * part) as u32 {
            let a = (i as f32 - 51.0).to_radians();
            let (x, y) = (1722.0 + 157.0 * a.sin(), 1005.0 - 157.0 * a.cos());
            canvas.fill(x as u32 - 6, y as u32 - 6, 12, 12, color);
        }
        canvas.shot().energy()
    };
    let yellow = arc(1.0, [255, 200, 50]);
    assert_eq!((yellow.yellow, yellow.blue), (1.0, 0.0));
    let half = arc(0.5, [255, 200, 50]);
    assert!((0.45..0.6).contains(&half.yellow), "{half}");
    // 蓝色弧由紫到蓝渐变，两端都要认得。
    for color in [[132, 122, 245], [95, 150, 250]] {
        let blue = arc(1.0, color);
        assert_eq!((blue.yellow, blue.blue), (0.0, 1.0), "{color:?}");
    }
    let empty = arc(1.0, [226, 226, 234]);
    assert_eq!((empty.yellow, empty.blue), (0.0, 0.0));
}

/// 反例：伙伴的橙色特效压到随身栏上方，被当成选中了别的格，拆到一半误停。
#[test]
fn a_companion_effect_does_not_hide_the_block_in_hand() {
    let x = |slot: u32| 480 + 107 * slot;
    let mut canvas = Canvas::new();
    canvas.fill(x(SLOT) - 14, 865, 28, 24, [255, 170, 40]);
    canvas.fill(x(SLOT) - 45, 905, 90, 90, [255, 240, 10]);
    canvas.fill(x(5) - 24, 860, 48, 40, [255, 190, 30]);
    let shot = canvas.shot();
    assert_eq!(shot.selected_slot(), Some(5), "特效确实盖过了箭头");
    assert_eq!(shot.held_slot(SLOT..SLOT + 1), Some(SLOT));
    assert_eq!(shot.held_slot(5..6), None);
}

/// 反例：随身栏往下弯，第 5 格的底盘比第 4 格低几个像素，下半又被绿光盖住，换过去后被当成没拿起来。
#[test]
fn a_lit_slot_is_seen_wherever_the_bar_bends() {
    for low in [950, 953, 956, 960] {
        let mut canvas = Canvas::new();
        canvas.fill(250, 880, 1300, 130, [241, 241, 243]);
        let x = 480 + 107 * 4;
        for (dx, dy) in (-42..=42i32).flat_map(|dx| (-42..=0i32).map(move |dy| (dx, dy))) {
            if dx * dx + dy * dy <= 42 * 42 {
                canvas.fill((x + dx) as u32, (low + dy) as u32, 1, 1, [255, 246, 10]);
            }
        }
        let shot = canvas.shot();
        assert!(shot.slot_lit(4), "底盘中心在 {low}");
        assert_eq!(shot.held_slot(0..4), None);
        assert_eq!(shot.held_slot(5..9), None);
    }
}

/// 反例：走完一格马上敲时镜头还在跟上，直接比较会把背景移动误当成方块消失。
#[test]
fn a_moving_camera_alone_is_not_a_broken_block() {
    let scene = |dx: u32, block: bool| {
        let mut canvas = Canvas::new();
        for i in 0..60u32 {
            let shade = 40 + (i * 37 % 150) as u8;
            canvas.fill(
                300 + i * 211 % 1300 - dx,
                100 + i * 97 % 700,
                60,
                40,
                [shade; 3],
            );
        }
        if block {
            canvas.fill(800 - dx, 300, 300, 260, [250, 140, 30]);
        }
        canvas.shot().thumb()
    };
    let before = scene(0, true);
    let (still, broken) = (scene(64, true), scene(64, false));
    assert!(still.change(&before) > 5.5, "不对齐就会误判");
    assert!(still.change_after(&before, still.shift(&before).unwrap()) < 1.0);
    assert!(broken.change_after(&before, broken.shift(&before).unwrap()) > 5.5);
}

/// 帽兜压低时身体只露出两小条蓝色，不能把身旁更靠近画面中央的磁铁当成身体。
#[test]
fn the_floater_is_its_body_and_not_its_magnet() {
    let mut c = Canvas::new();
    let (hood, blue) = ([218, 190, 213], [110, 180, 220]);
    c.fill(1000, 560, 160, 110, hood);
    c.fill(1000, 670, 30, 30, blue);
    c.fill(1130, 670, 30, 30, blue);
    c.fill(950, 540, 30, 30, blue);
    let (x, y) = c.shot().floater().expect("认得出角色");
    assert!((x - 135).abs() <= 2 && (y - 77).abs() <= 3, "({x}, {y})");
}

/// 实机：角色一下移开两格，原处放置冒的烟里有一小团同色，跟踪粘在烟上，走两格被估成不到一格。
#[test]
fn a_puff_left_behind_is_not_the_body() {
    let mut c = Canvas::new();
    let hood = [218, 190, 213];
    c.fill(890, 400, 140, 110, hood);
    c.fill(940, 600, 32, 32, hood);
    let shot = c.shot();
    assert_eq!(shot.floater_near((119, 77), 18), None);
    let (x, y) = shot.floater_near((119, 77), 30).expect("放宽后认得出");
    assert!((x - 120).abs() <= 2 && (y - 57).abs() <= 3, "({x}, {y})");
}

/// 实机：帽子上的圈把角色分成帽子和身子两团，侧移后帽子那团更靠近画面中央，角色位置被认高了七格缩略像素，
/// 目标格的投影跟着高出约 60 像素。同一个角色的几团里取最大的一团。
#[test]
fn a_hat_split_from_the_body_is_not_the_floater() {
    let mut c = Canvas::new();
    let (hood, ring) = ([218, 190, 213], [250, 215, 60]);
    c.fill(800, 512, 64, 56, hood);
    c.fill(768, 568, 104, 8, ring);
    c.fill(768, 576, 104, 56, hood);
    let (x, y) = c.shot().floater().expect("认得出角色");
    assert!((x - 102).abs() <= 1 && (y - 75).abs() <= 1, "({x}, {y})");
    // 离得远的另一团不是同一个角色，仍取最近的。
    let mut c = Canvas::new();
    c.fill(900, 520, 80, 64, hood);
    c.fill(1040, 500, 120, 90, hood);
    let (x, y) = c.shot().floater().expect("认得出角色");
    assert!((x - 117).abs() <= 1 && (y - 68).abs() <= 1, "({x}, {y})");
}

/// 画一个飘浮的角色：白天、傍晚、夜里各用实机量到的颜色。
fn scene([grass, path, hood, body]: [[u8; 3]; 4]) -> Canvas {
    let mut c = Canvas::new();
    c.fill(0, 0, WIDTH, 800, grass);
    c.fill(300, 300, 700, 480, path);
    c.fill(900, 500, 130, 70, hood);
    c.fill(910, 570, 110, 50, body);
    c
}

/// 反例：晚霞里帽兜近乎白色、身体发青，按白天的颜色认不出，开工前就停。
#[test]
fn the_floater_is_found_in_every_light() {
    for (name, colors) in [
        (
            "白天",
            [
                [140, 175, 70],
                [215, 190, 130],
                [218, 190, 213],
                [110, 180, 220],
            ],
        ),
        (
            "傍晚",
            [
                [185, 200, 45],
                [255, 183, 75],
                [229, 192, 186],
                [164, 196, 185],
            ],
        ),
        (
            "夜里",
            [
                [60, 120, 70],
                [169, 143, 177],
                [192, 181, 249],
                [122, 176, 250],
            ],
        ),
    ] {
        let found = scene(colors).shot().floater();
        let (x, y) = found.unwrap_or_else(|| panic!("{name}认不出角色"));
        assert!(
            (x - 120).abs() <= 2 && (y - 69).abs() <= 4,
            "{name} ({x}, {y})"
        );
    }
}

/// 反例：夜里沙块也发蓝、水面更蓝，都不能当成角色。
#[test]
fn sand_and_water_at_night_are_not_the_floater() {
    let mut c = Canvas::new();
    c.fill(0, 0, WIDTH, 800, [60, 120, 70]);
    c.fill(880, 480, 100, 100, [146, 154, 218]);
    c.fill(1080, 480, 100, 100, [30, 40, 215]);
    assert_eq!(c.shot().floater(), None);
}

/// 反例：夜里光线十几秒就变几级，整片都“不同”，认不出 4 块预览的摆放方向。
#[test]
fn a_change_of_light_is_not_a_preview() {
    let scene = |light: u8, preview: bool| {
        let mut c = Canvas::new();
        c.fill(0, 0, WIDTH, 800, [90 + light; 3]);
        if preview {
            c.fill(1100, 250, 90, 260, [130 + light; 3]);
        }
        c.shot().thumb()
    };
    let one = scene(0, false);
    assert!(scene(8, false).beside(&one, (120, 69)) < 1.0);
    assert!(scene(8, true).beside(&one, (120, 69)) > 8.0);
}

/// 反例：白天站在红屋顶和木地板之间，画面整体偏暖而被当成傍晚；脚下青绿色石阶也像傍晚的角色，
/// 两者连成一大片，超过大小上限后就认不出角色。
#[test]
fn a_red_roof_by_day_is_not_dusk() {
    let mut c = Canvas::new();
    c.fill(0, 0, WIDTH, 800, [225, 160, 60]);
    c.fill(0, 0, 700, 800, [225, 25, 45]);
    c.fill(780, 420, 330, 360, [126, 165, 148]);
    c.fill(900, 500, 130, 70, [218, 190, 213]);
    c.fill(910, 570, 110, 50, [110, 180, 220]);
    let (x, y) = c.shot().floater().expect("认得出角色");
    assert!((x - 120).abs() <= 2 && (y - 69).abs() <= 4, "({x}, {y})");
}

#[test]
fn regression_partial_95() {
    let mut m = Memory::default();
    assert!(m.teach(&Canvas::new().count(95, 0, 3).shot().count_glyphs(SLOT), 95));
    assert_eq!(read(&m, Canvas::new().count(94, 0, 3)), None);
}
#[test]
fn regression_flat() {
    for shade in [0, 60, 128, 245] {
        let mut c = Canvas::new();
        c.fill(0, 0, 1920, 1080, [shade; 3]);
        let t = c.shot().thumb();
        assert_eq!(t.shift(&t), None);
    }
}
#[test]
fn regression_fake_dialog() {
    let mut c = Canvas::new();
    for (x, y) in [(1440, 660), (1480, 672), (1440, 690)] {
        c.fill(x, y, 1, 1, [255, 255, 0]);
    }
    assert!(!c.shot().yes_chosen());
}
#[test]
fn cold_start_cannot_infer_want() {
    for start in 4..=9 {
        let mut m = Memory::default();
        assert!(m.teach(
            &Canvas::new().count(start, 0, 3).shot().count_glyphs(SLOT),
            start
        ));
        let before = serde_json::to_vec(&m).unwrap();
        for n in 1..=9 {
            if n != start && n + 1 != start {
                assert_eq!(read(&m, Canvas::new().count(n, 0, 3)), None);
            }
        }
        assert_eq!(before, serde_json::to_vec(&m).unwrap());
    }
}
#[test]
fn stripes_are_ambiguous() {
    let mut c = Canvas::new();
    for x in (0..1920).step_by(32) {
        c.fill(x, 0, 16, 1080, [220; 3]);
    }
    let t = c.shot().thumb();
    assert_eq!(t.shift(&t), None);
}

#[test]
fn failed_teaching_keeps_neither_digit() {
    let mut m = Memory::default();
    let glyphs = |n| Canvas::new().count(n, 0, 3).shot().count_glyphs(SLOT);
    assert!(m.teach(&glyphs(4), 4));
    let before = serde_json::to_vec(&m).unwrap();
    assert!(!m.teach(&glyphs(12), 14));
    assert!(before == serde_json::to_vec(&m).unwrap());
}

#[test]
fn repair_tens_are_unknown_not_blank() {
    let mut m = taught();
    let x = 480 + 107 * SLOT + 7;
    for n in [39, 49, 59, 69, 89, 99] {
        for (y, w, h) in [(if n == 39 { 966 } else { 973 }, 6, 1), (960, 20, 34)] {
            let mut c = Canvas::new().count(n, 0, 3);
            c.fill(x, y, w, h, INK);
            let pair = c.shot().count_glyphs(SLOT);
            assert_eq!(m.read(&pair), None, "{n}");
            for mem in [&mut m, &mut Memory::default()] {
                let old = serde_json::to_value(&*mem).unwrap();
                assert!(!mem.teach(&pair, n));
                assert_eq!(serde_json::to_value(&*mem).unwrap(), old);
            }
        }
    }
    for noise in 1..12 {
        let mut c = Canvas::new().count(9, 0, 3);
        c.fill(x + 4, 970, noise, 1, INK);
        assert_eq!(read(&m, c), None);
    }
}
