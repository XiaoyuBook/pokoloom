//! 关闭窗口不能悄悄丢掉改动，也不能让窗口关不掉。

use pokoloom_desktop::close::{BUTTONS, CloseGuard, CloseRequest};

fn unsaved() -> CloseGuard {
    let mut guard = CloseGuard::default();
    let epoch = guard.begin_session();
    guard.sync(epoch, 1, true);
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
    let epoch = guard.begin_session();
    guard.sync(epoch, 2, true);
    guard.sync(epoch, 1, false);
    assert!(guard.unsaved);
    assert_eq!(guard.revision(), 2);
    assert!(!guard.is_blocking());
}

#[test]
fn same_revision_sync_cannot_clear_unsaved_state() {
    let mut guard = CloseGuard::default();
    let epoch = guard.begin_session();
    guard.sync(epoch, 2, true);
    guard.sync(epoch, 2, false);
    assert!(guard.unsaved);
    assert_eq!(guard.revision(), 2);
    guard.sync(epoch, 3, false);
    assert!(!guard.unsaved);
    assert_eq!(guard.revision(), 3);
}

#[test]
fn refresh_resets_sequence_and_still_prompts_on_new_edits() {
    let mut guard = CloseGuard::default();
    let first = guard.begin_session();
    for (r, d) in [(1, false), (2, true), (3, false), (4, true), (5, false)] {
        guard.sync(first, r, d);
    }
    // 刷新后新页面申请新会话代际，序号从 1 重新开始。
    let refreshed = guard.begin_session();
    assert_ne!(refreshed, first);
    guard.sync(refreshed, 1, false);
    guard.sync(refreshed, 2, true);
    let token = guard.begin_check();
    assert!(guard.finish_check(token, refreshed, true, 3));
    assert_eq!(guard.request(), CloseRequest::Ask);
    assert!(guard.prompt_description().contains("没保存的改动"));
}

#[test]
fn refresh_after_discard_allows_clean_close() {
    let mut guard = CloseGuard::default();
    let first = guard.begin_session();
    guard.sync(first, 5, true);
    let refreshed = guard.begin_session();
    guard.sync(refreshed, 1, false);
    let token = guard.begin_check();
    assert!(guard.finish_check(token, refreshed, false, 2));
    assert_eq!(guard.request(), CloseRequest::Close);
}

#[test]
fn stale_epoch_sync_and_check_are_ignored() {
    let mut guard = CloseGuard::default();
    let old = guard.begin_session();
    guard.sync(old, 10, true);
    let current = guard.begin_session();
    guard.sync(current, 1, false);

    // 旧页迟到的脏状态或标记未知都不得污染新会话。
    guard.sync(old, 11, true);
    guard.mark_sync_unknown(old);
    assert!(!guard.unsaved);

    // 旧页迟到的关窗确认也不得覆盖新会话。
    let token = guard.begin_check();
    assert!(!guard.finish_check(token, old, true, 12));
    assert!(guard.finish_check(token, current, false, 2));
    assert_eq!(guard.request(), CloseRequest::Close);
}

#[test]
fn delayed_sync_times_out_to_conservative_prompt() {
    let mut guard = CloseGuard::default();
    let token = guard.begin_check();
    assert!(guard.is_blocking());
    assert!(guard.timeout_check(token));
    assert!(guard.prompt_description().contains("无法确认"));
    assert_eq!(guard.request(), CloseRequest::Wait);
    assert!(guard.is_blocking());
    assert!(!guard.answer(Some("返回")));
    assert!(!guard.is_blocking());
}

#[test]
fn late_close_check_response_cannot_clear_newer_state() {
    let mut guard = CloseGuard::default();
    let epoch = guard.begin_session();
    guard.sync(epoch, 2, true);
    let token = guard.begin_check();
    guard.sync(epoch, 3, true);
    assert!(guard.finish_check(token, epoch, false, 1));
    assert!(guard.unsaved);
    assert_eq!(guard.revision(), 3);
}

#[test]
fn sync_during_check_keeps_handshake_open_until_confirmation() {
    let mut guard = CloseGuard::default();
    let epoch = guard.begin_session();
    let token = guard.begin_check();
    guard.sync(epoch, 4, true);
    assert!(guard.finish_check(token, epoch, true, 4));
    assert_eq!(guard.request(), CloseRequest::Ask);
}

/// 穷举覆盖编辑、保存、刷新（换代际）、关窗握手、超时与回答的操作顺序：
/// 最多只有一个提示，干净且已知时总能关掉，有改动或未知状态时不会静默退出。
#[test]
fn every_sequence_keeps_at_most_one_prompt() {
    const STEPS: u32 = 6;
    const OPS: u32 = 6;
    for sequence in 0..OPS.pow(STEPS) {
        let mut guard = CloseGuard::default();
        let mut epoch = guard.begin_session();
        let mut rev = 1_u64;
        guard.sync(epoch, rev, false);
        let mut prompts = 0;
        for step in 0..STEPS {
            match sequence / OPS.pow(step) % OPS {
                // 0: 标记有改动
                0 => {
                    rev += 1;
                    guard.sync(epoch, rev, true);
                }
                // 1: 标记已保存
                1 => {
                    rev += 1;
                    guard.sync(epoch, rev, false);
                }
                // 2: 刷新页面（重置序号、换新代际）
                2 => {
                    epoch = guard.begin_session();
                    rev = 0;
                }
                // 3: 发起关窗握手并收到当前会话确认
                3 if guard.is_idle() => {
                    let token = guard.begin_check();
                    rev += 1;
                    assert!(guard.finish_check(token, epoch, guard.unsaved, rev));
                    match guard.request() {
                        CloseRequest::Close => assert!(!guard.unsaved, "{sequence}"),
                        CloseRequest::Ask => {
                            prompts += 1;
                        }
                        CloseRequest::Wait => {
                            assert_eq!(prompts, 1, "{sequence}");
                        }
                    }
                }
                // 4: 发起关窗握手并超时
                4 if guard.is_idle() => {
                    let token = guard.begin_check();
                    assert!(guard.timeout_check(token));
                    prompts += 1;
                    assert!(guard.prompt_description().contains("无法确认"));
                }
                // 5: 回答关闭提示（返回）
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
