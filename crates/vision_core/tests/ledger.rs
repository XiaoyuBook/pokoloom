//! 仅构造事实，不使用图像、采集设备、系统时钟或回放工具。
use std::collections::BTreeMap;
use vision_core::{gate::*, observer::*};
fn gate() -> Gate {
    Gate::new(Policy {
        frame_width: 160,
        frame_height: 120,
        post_place_min_target_mad: 20.,
        post_place_min_target_changed_ratio: 0.4,
        post_place_max_neighbor_mad: 15.,
        post_place_max_neighbor_to_target_ratio: 0.75,
        max_frame_age_ms: 500,
        max_baseline_age_ms: 500,
        latency_upper_bound_ms: 100,
        liveness_ttl_ms: 2000,
        min_move_displacement_px: 3.,
        settle_jitter_px: 1.,
        stable_frames: 2,
    })
}
fn act(g: &mut Gate, id: u64, t: u64, action: ActionKind) -> Vec<Settlement> {
    g.notify_action(&ActionEvent {
        event_id: id,
        at_ms: t,
        action,
    })
    .unwrap()
}
fn frame(
    g: &mut Gate,
    seq: u64,
    t: u64,
    generation: u64,
    x: u32,
    occupied: bool,
    fault: u64,
) -> FrameEvaluation {
    let input = if fault == 1 {
        FrameInput::Corrupt {
            frame_seq: Some(seq),
            captured_at_ms: Some(t),
        }
    } else {
        FrameInput::Valid {
            frame: Header {
                video_generation: generation,
                frame_seq: seq,
                captured_at_ms: t,
                width: 160,
                height: 120,
                layout_valid: true,
            },
            eval_now_ms: None,
        }
    };
    g.process_frame(input, |frame, reference| {
        if fault == 2 {
            return None;
        }
        let cell_state = if occupied {
            CellState::Occupied
        } else {
            CellState::Empty
        };
        Some(Facts {
            locator: LocatorOutcome::Located {
                x,
                y: 32,
                score: 1.,
                uniqueness_margin: Some(0.4),
            },
            mode: ModeCredibility::Credible,
            occluded: fault == 3,
            cell_state,
            sample: Some(SampleKey {
                frame,
                target_rect: rect_cfg(x, 32, 12, 12),
            }),
            readable_neighbors: 1,
            difference: reference.map(|key| Difference {
                key,
                target_state: cell_state,
                target_mad: if occupied { 80. } else { 0. },
                target_ratio: 1.,
                max_neighbor_mad: if fault == 4 { 90. } else { 0. },
            }),
        })
    })
}
fn ready(g: &mut Gate) {
    frame(g, 1, 0, 1, 16, false, 0);
    assert!(act(g, 1, 10, ActionKind::Move).is_empty());
    for (i, t) in [20, 30, 40].into_iter().enumerate() {
        let e = frame(g, i as u64 + 2, t, 1, 32, false, 0);
        assert_eq!(e.decision == PlaceDecision::Allowed, i == 2);
    }
}
#[test]
fn interrupted_place_always_locks_review() {
    for case in 0..9 {
        let mut g = gate();
        ready(&mut g);
        assert!(act(&mut g, 2, 50, ActionKind::Place).is_empty());
        let (out, reason) = match case {
            0 => (
                act(&mut g, 3, 60, ActionKind::CameraShift)[0],
                Reason::ViewInvalidated,
            ),
            1 => (act(&mut g, 3, 60, ActionKind::Move)[0], Reason::Superseded),
            2 => (
                frame(&mut g, 5, 60, 2, 32, true, 0).settlement.unwrap(),
                Reason::AbortedByGenerationChange,
            ),
            3 => (
                frame(&mut g, 5, 60, 1, 32, true, 1).settlement.unwrap(),
                Reason::AbortedByStreamFault,
            ),
            4 => (
                frame(&mut g, 5, 60, 1, 32, true, 2).settlement.unwrap(),
                Reason::AbortedByStreamFault,
            ),
            5 => (
                frame(&mut g, 5, 150, 1, 32, false, 0).settlement.unwrap(),
                Reason::FailedOrFrozen,
            ),
            6 => (
                frame(&mut g, 5, 60, 1, 32, true, 4).settlement.unwrap(),
                Reason::NeighborChangedAmbiguous,
            ),
            7 => (
                g.finish_stream().settlement.unwrap(),
                Reason::IncompleteAtEof,
            ),
            _ => (g.reset_segment().unwrap(), Reason::SegmentReset),
        };
        assert_eq!((out.event_id, out.reason), (2, reason));
        if case < 7 {
            frame(&mut g, 6, 200, 1, 32, false, 0);
            assert_eq!(
                act(&mut g, 4, 210, ActionKind::Move)[0].reason,
                Reason::PlaceNeedsReview
            );
            for seq in 7..12 {
                let e = frame(&mut g, seq, 300 + seq * 10, 1, 64, false, 0);
                assert_eq!(
                    e.decision,
                    PlaceDecision::Denied(if case == 5 {
                        DenyReason::FrozenUnresponsive
                    } else {
                        DenyReason::PlaceNeedsReview
                    })
                );
            }
        }
        assert!(g.finish_stream().settlement.is_none());
        assert_eq!(
            act(&mut g, 5, 9000, ActionKind::Move)[0].reason,
            Reason::UnobservedAfterEof
        );
        g.reset_segment();
        ready(&mut g);
    }
}
#[test]
fn invalid_actions_do_not_expire_or_replace_probe() {
    let mut g = gate();
    frame(&mut g, 1, 0, 1, 16, false, 0);
    act(&mut g, 1, 10, ActionKind::Move);
    assert!(frame(&mut g, 2, 110, 1, 16, false, 0).frozen_latched);
    act(&mut g, 2, 120, ActionKind::Move);
    for (id, t) in [(0, 999), (1, 999), (2, 999), (3, 119)] {
        assert!(
            g.notify_action(&ActionEvent {
                event_id: id,
                at_ms: t,
                action: ActionKind::Place
            })
            .is_err()
        );
    }
    assert_eq!(
        frame(&mut g, 3, 220, 1, 32, false, 0)
            .settlement
            .unwrap()
            .reason,
        Reason::Moved
    );
    frame(&mut g, 4, 230, 1, 32, false, 0);
    assert_eq!(
        frame(&mut g, 5, 240, 1, 32, false, 0).decision,
        PlaceDecision::Allowed
    );
    act(&mut g, 3, 250, ActionKind::Place);
    for t in [300, 350] {
        let e = frame(&mut g, t, t, 1, 64, true, 0);
        assert_eq!(e.post_place == PostPlaceOutcome::Confirmed, t == 350);
    }
}
#[test]
fn random_delayed_responses_and_faults() {
    let mut seed = 0x375a91_u64;
    let mut rnd = |n: u64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 32) % n
    };
    let mut g = gate();
    let (mut allows, mut successes, mut conflicts) = (0, 0, 0);
    for segment in 0..2000 {
        let (mut generation, mut x, mut occupied, mut t, mut id) = (1, 16, false, 0, 0);
        let mut scheduled = Vec::new();
        let mut open = BTreeMap::new();
        let mut review = false;
        let mut isolated = 0;
        for seq in 1..=10 + rnd(45) {
            t += [0, 1, 10, 20, 40, 99, 100, 101][rnd(8) as usize];
            for _ in 0..match rnd(16) {
                0 => 2,
                1..=4 => 1,
                _ => 0,
            } {
                id += 1;
                let kind = match rnd(12) {
                    0 => ActionKind::CameraShift,
                    1 => ActionKind::Custom,
                    2..=4 => ActionKind::Place,
                    _ => ActionKind::Move,
                };
                let delay = [1, 20, 40, 80, 99, 100, 101][rnd(7) as usize];
                if rnd(6) != 0 {
                    scheduled.push((t + delay, kind));
                }
                open.insert(id, (kind, t + 100));
                for s in act(&mut g, id, t, kind) {
                    let (k, dl) = open.remove(&s.event_id).unwrap();
                    assert_eq!(k, s.kind);
                    if s.kind == ActionKind::Place {
                        review = true;
                    }
                    if s.kind != ActionKind::Place && !matches!(s.reason, Reason::TimedOut) {
                        isolated = isolated.max(dl);
                    }
                    if s.reason == Reason::AmbiguousResponse {
                        conflicts += 1;
                    }
                }
            }
            scheduled.retain(|&(due, kind)| {
                if due > t {
                    return true;
                }
                if kind == ActionKind::Place {
                    occupied = true;
                } else {
                    x = if x == 16 { 32 } else { 16 };
                }
                false
            });
            let fault = rnd(42);
            if fault == 5 {
                generation += 1;
            }
            let e = frame(&mut g, seq, t, generation, x, occupied, fault);
            if let Some(s) = e.settlement {
                let (k, dl) = open.remove(&s.event_id).unwrap();
                assert_eq!(k, s.kind);
                if s.kind == ActionKind::Place && s.reason != Reason::Confirmed {
                    review = true;
                }
                if s.kind != ActionKind::Place
                    && !matches!(s.reason, Reason::Moved | Reason::TimedOut)
                {
                    isolated = isolated.max(dl);
                }
                if matches!(s.reason, Reason::Moved | Reason::Confirmed) {
                    assert!(t > isolated);
                    successes += 1;
                }
            }
            if e.decision == PlaceDecision::Allowed {
                assert!(
                    open.is_empty() && t > isolated && !review,
                    "segment={segment} seq={seq}"
                );
                allows += 1;
            }
        }
        let end = if rnd(2) == 0 {
            g.reset_segment()
        } else {
            let s = g.finish_stream().settlement;
            assert!(g.finish_stream().settlement.is_none());
            g.reset_segment();
            s
        };
        if let Some(s) = end {
            assert_eq!(open.remove(&s.event_id).map(|(k, _)| k), Some(s.kind));
        }
        assert!(open.is_empty());
    }
    assert!(allows > 50 && successes > 100 && conflicts > 10);
}

#[test]
fn overlap_never_credits_a_delayed_displacement_and_eof_precedes_tail() {
    for delay in [0, 1, 40, 99, 100] {
        let mut g = gate();
        ready(&mut g);
        assert!(act(&mut g, 2, 50, ActionKind::Move).is_empty());
        let t = 50 + delay;
        let both = act(&mut g, 3, t, ActionKind::Move);
        assert_eq!(
            both.iter()
                .map(|s| (s.event_id, s.reason))
                .collect::<Vec<_>>(),
            [(2, Reason::Superseded), (3, Reason::AmbiguousResponse)]
        );
        for dt in [0, 50, 99, 100] {
            let e = frame(&mut g, 5 + dt, t + dt, 1, 48, false, 0);
            assert_eq!(e.decision, PlaceDecision::Denied(DenyReason::Quarantined));
            assert!(e.settlement.is_none());
        }
        frame(&mut g, 106, t + 101, 1, 64, false, 0);
        assert!(act(&mut g, 4, t + 102, ActionKind::Move).is_empty());
        let eof = g.finish_stream();
        assert!(eof.had_pending_move);
        assert_eq!(eof.settlement.unwrap().reason, Reason::IncompleteAtEof);
        for id in 5..10 {
            assert_eq!(
                act(&mut g, id, u64::MAX, ActionKind::Place)[0].reason,
                Reason::UnobservedAfterEof
            );
        }
        assert!(g.finish_stream().settlement.is_none());
    }
}

#[test]
fn non_place_immediate_actions_quarantine_delayed_displacement() {
    // 最小反例（t=50/55/60/70/90）与多延迟遍历：Custom / CameraShift 的延迟位移不得归因于后续 Move 或提前 Allowed。
    for (kind, expected_reason) in [
        (ActionKind::Custom, Reason::Unsupported),
        (ActionKind::CameraShift, Reason::ViewInvalidated),
    ] {
        // 1) 精确最小反例时序
        {
            let mut g = gate();
            ready(&mut g);
            let out = act(&mut g, 2, 50, kind);
            assert_eq!(out.len(), 1);
            assert_eq!((out[0].event_id, out[0].reason), (2, expected_reason));

            let e55 = frame(&mut g, 5, 55, 1, 32, false, 0);
            assert_eq!(e55.decision, PlaceDecision::Denied(DenyReason::Quarantined));

            let out_move = act(&mut g, 3, 60, ActionKind::Move);
            assert_eq!(out_move.len(), 1);
            assert_eq!(
                (out_move[0].event_id, out_move[0].reason),
                (3, Reason::Quarantined)
            );

            for (seq, t) in [(6, 70), (7, 80), (8, 90), (9, 160)] {
                let e = frame(&mut g, seq, t, 1, 48, false, 0);
                assert_eq!(e.decision, PlaceDecision::Denied(DenyReason::Quarantined));
                assert!(e.settlement.is_none());
            }

            // 严格越过隔离截止期 160ms 后，重采基线 -> 独立 Move -> 连续 2 帧稳定才放行。
            frame(&mut g, 10, 161, 1, 48, false, 0);
            assert!(act(&mut g, 4, 162, ActionKind::Move).is_empty());
            assert_eq!(
                frame(&mut g, 11, 180, 1, 64, false, 0)
                    .settlement
                    .unwrap()
                    .reason,
                Reason::Moved
            );
            assert_eq!(
                frame(&mut g, 12, 190, 1, 64, false, 0).decision,
                PlaceDecision::Denied(DenyReason::Stabilizing)
            );
            assert_eq!(
                frame(&mut g, 13, 200, 1, 64, false, 0).decision,
                PlaceDecision::Allowed
            );
        }

        // 2) 1..=100ms 多档延迟属性核验：隔离窗内均不归因、不放行。
        for delay in [1u64, 10, 20, 50, 99, 100] {
            let mut g = gate();
            ready(&mut g);
            assert_eq!(act(&mut g, 2, 50, kind)[0].reason, expected_reason);
            let move_at = 50 + (delay / 2).max(1);
            if move_at > 51 {
                frame(&mut g, 5, move_at - 1, 1, 32, false, 0);
            }
            assert_eq!(
                act(&mut g, 3, move_at, ActionKind::Move)[0].reason,
                Reason::Quarantined
            );
            for (seq, t) in (6..).zip([50 + delay, 50 + delay + 10, move_at + 100]) {
                let e = frame(&mut g, seq, t, 1, 48, false, 0);
                assert_eq!(e.decision, PlaceDecision::Denied(DenyReason::Quarantined));
                assert!(e.settlement.is_none());
            }
        }
    }
}
