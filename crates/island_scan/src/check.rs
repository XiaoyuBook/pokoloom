//! 排查用：每张照片里泥路的两条边落在地面的哪里。镜头和位置都对时，边应当落在半格上。

use island_scan::{
    fit::{Frame, eye_from_body},
    lens::Lens,
};

pub fn run(frames: &[Frame], lens: &Lens, body_height: f64) {
    for frame in frames {
        let Some(eye) = eye_from_body(frame, lens, body_height) else {
            continue;
        };
        println!(
            "角色在 {:?}，身体在画面 ({:.0},{:.0})，镜头 {:.2},{:.2}（落后 {:.2}）",
            frame.cell,
            frame.body.0,
            frame.body.1,
            eye.0,
            eye.1,
            eye.1 - f64::from(frame.cell.1)
        );
        for row in (280..840).step_by(40) {
            let v = f64::from(row);
            // 这一行里最长的一段泥路。
            let (mut best, mut start): ((f64, f64), Option<f64>) = ((0.0, 0.0), None);
            let mut cut = false;
            for col in (8..1912).step_by(2) {
                let u = f64::from(col);
                match (frame.mud(u, v), start) {
                    (Some(true), None) => start = Some(u),
                    (Some(true), Some(_)) => {}
                    (other, Some(s)) => {
                        if u - s > best.1 - best.0 {
                            best = (s, u);
                            cut = other.is_none();
                        }
                        start = None;
                    }
                    _ => {}
                }
            }
            if best.1 - best.0 < 40.0 {
                continue;
            }
            let (Some(l), Some(r)) = (
                lens.land(best.0, v, lens.height),
                lens.land(best.1, v, lens.height),
            ) else {
                continue;
            };
            println!(
                "    行 {row}：前方 {:5.2} 格（z={:5.2}），泥路 x 从 {:5.2} 到 {:5.2}，宽 {:.2}{}",
                l.1,
                eye.1 + l.1,
                eye.0 + l.0,
                eye.0 + r.0,
                r.0 - l.0,
                if cut { "（被遮住截断）" } else { "" }
            );
        }
    }
}
