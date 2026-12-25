//! 关闭窗口不能悄悄丢掉改动，也不能让窗口关不掉。

use pokoloom_desktop::close::{BUTTONS, CloseGuard, CloseRequest};

fn unsaved() -> CloseGuard {
    let mut guard = CloseGuard::default();
    guard.unsaved = true;
    guard
}

#[test]
fn only_an_explicit_discard_exits() {
    // 默认按钮是第一个，直接按 Enter 等于选中它。
    let default = BUTTONS[0];
    let answers = [
        (Some(default), false),
        (Some("返回"), false),
        (Some("不保存并退出"), true),
        (None, false),
        (Some(""), false),
        (Some("Cancel"), false),
        (Some("不保存"), false),
    ];
    for (chosen, exits) in answers {
        let mut guard = unsaved();
        assert_eq!(guard.request(), CloseRequest::Ask);
        assert_eq!(guard.answer(chosen), exits, "{chosen:?}");
    }
    assert!(BUTTONS.contains(&"不保存并退出") && BUTTONS.contains(&"返回"));
}

#[test]
fn stale_sync_cannot_clear_newer_unsaved_state() {
    let mut guard = CloseGuard::default();
    guard.sync(2, true);
    guard.sync(1, false);
    assert!(guard.unsaved);
    assert_eq!(guard.revision(), 2);
    assert!(!guard.is_blocking());
}

/// 穷举八步以内的全部操作顺序：最多只有一个提示，没有要保存的内容时总能关掉，
/// 有改动时没有明确回答就不会退出。
#[test]
fn every_sequence_keeps_at_most_one_prompt() {
    const STEPS: u32 = 8;
    for sequence in 0..4_u32.pow(STEPS) {
        let mut guard = CloseGuard::default();
        let mut prompts = 0;
        for step in 0..STEPS {
            match sequence / 4_u32.pow(step) % 4 {
                0 => guard.unsaved = true,
                1 => guard.unsaved = false,
                2 => match guard.request() {
                    CloseRequest::Close => assert!(!guard.unsaved, "{sequence}"),
                    CloseRequest::Ask => {
                        assert!(guard.unsaved, "{sequence}");
                        prompts += 1;
                    }
                    CloseRequest::Wait => {
                        assert!(guard.unsaved && prompts == 1, "{sequence}");
                    }
                },
                _ if prompts > 0 => {
                    assert!(!guard.answer(Some("返回")), "{sequence}");
                    prompts -= 1;
                }
                _ => {}
            }
            assert!(prompts <= 1, "叠出了第二个提示：{sequence}");
        }
    }
}
