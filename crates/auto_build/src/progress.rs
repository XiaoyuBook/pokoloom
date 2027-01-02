//! 给别的程序看的进度：每到一个阶段往标准输出写一行 JSON，默认不开。
//!
//! 打开后标准输出只有这些行，给人看的文字改走标准错误。字段见 `README.md`，只增不改：
//! `stage` 必有；`fly`、`build` 另有 `done`、`total`；`stopped` 另有 `why`。
//! 按线程开关：流程都在主线程上走，测试之间也不会串。

use serde::Serialize;
use std::{cell::RefCell, fmt::Display, io::Write};

#[derive(Serialize)]
#[serde(tag = "stage", rename_all = "lowercase")]
pub(crate) enum Stage<'a> {
    /// 起飞前检查。
    Check,
    /// 航线共几格，画面确认走了几格。空中要补走时 `total` 会变大。
    Fly {
        done: u32,
        total: u32,
    },
    /// 看画面认自己在哪一格。
    Locate,
    /// 施工共几步，核对完几步。
    Build {
        done: usize,
        total: usize,
    },
    /// 全部做完；与 `Stopped` 必居其一，是最后一行。
    Done,
    Stopped {
        why: &'a str,
    },
}

type Sink = Box<dyn FnMut(&str)>;
thread_local! {
    static SINK: RefCell<Option<Sink>> = const { RefCell::new(None) };
}

/// 从现在起写进度。对方关了管道也不影响飞行，所以写失败不管。
pub(crate) fn start() {
    open(Box::new(|line| {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{line}").and_then(|()| out.flush());
    }));
}

fn open(sink: Sink) {
    SINK.set(Some(sink));
}

pub(crate) fn tell(stage: Stage) {
    SINK.with_borrow_mut(|sink| {
        if let Some(sink) = sink {
            sink(&serde_json::to_string(&stage).expect("字段都能写成 JSON"));
        }
    });
}

/// 给人看的一行。开着进度时让出标准输出。
pub(crate) fn say(text: impl Display) {
    if SINK.with_borrow(Option::is_some) {
        let _ = writeln!(std::io::stderr(), "{text}");
    } else {
        println!("{text}");
    }
}

/// 跑一段，收下其间写出的各行。
#[cfg(test)]
pub(crate) fn heard(work: impl FnOnce()) -> Vec<serde_json::Value> {
    let lines = std::rc::Rc::new(RefCell::new(Vec::new()));
    let into = lines.clone();
    open(Box::new(move |line| {
        into.borrow_mut().push(serde_json::from_str(line).unwrap());
    }));
    work();
    SINK.set(None);
    lines.take()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 别的程序照这些字段读，改了就是坏了约定。
    #[test]
    fn the_lines_keep_their_shape() {
        let lines = heard(|| {
            tell(Stage::Check);
            tell(Stage::Fly { done: 3, total: 50 });
            tell(Stage::Locate);
            tell(Stage::Build { done: 0, total: 12 });
            tell(Stage::Done);
            tell(Stage::Stopped {
                why: "一\n\"二\""
            });
        });
        assert_eq!(
            lines,
            [
                json!({"stage": "check"}),
                json!({"stage": "fly", "done": 3, "total": 50}),
                json!({"stage": "locate"}),
                json!({"stage": "build", "done": 0, "total": 12}),
                json!({"stage": "done"}),
                json!({"stage": "stopped", "why": "一\n\"二\""}),
            ]
        );
    }
}
