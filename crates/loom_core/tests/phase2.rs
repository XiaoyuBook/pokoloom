//! Phase 2 tests for Issue #18: IslandState, InventorySnapshot, and OperationCandidate.

use loom_core::blueprint::{Dimensions, Entity, Fill, Paint, Zone, ZoneKind};
use loom_core::codes::{ProjectionReasonCode, StateCode};
use loom_core::{
    Blueprint, CapabilityLevel, Catalog, CellClassification, CellState, ConfirmedPlacement,
    ConfirmedPlacementEvidence, ExecutionContext, ExecutionTarget, GridBox, InventorySnapshot,
    IslandPoint, IslandState, ItemStock, LandmarkAnchor, OperationCandidate, PlacementOutcome,
    PlacementVerification, Point, ProjectionLimits, RotationDeg, StockCheck, TargetSource,
    VisionCellState, VisionEvidence, VisionObservation,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

const SAMPLE: &str = include_str!("../../../tools/catalog/samples/catalog.sample.json");
const GROUND: &str = include_str!("../../../examples/blueprint_m1_ground_10x10.json");
const BENCHES: &str = include_str!("../../../examples/blueprint_rotating_furniture.json");

fn catalog() -> Catalog {
    Catalog::from_json_str(SAMPLE).unwrap()
}

fn ground() -> Blueprint {
    Blueprint::from_json_str(GROUND).unwrap()
}

fn benches() -> Blueprint {
    Blueprint::from_json_str(BENCHES).unwrap()
}

/// In-memory counterfactual catalog marking `blk_brick` and `furn_bench_2x1x1` as `hardware_l4`.
/// Never persisted as real hardware verification evidence.
fn hardware_catalog() -> Catalog {
    let mut raw: Value = serde_json::from_str(SAMPLE).unwrap();
    let mut source = raw["sources"][0].clone();
    source["kind"] = json!("upstream_pinned");
    source["source_id"] = json!("test-hw");
    source["upstream_repo"] = json!("test/fixture");
    source["upstream_commit"] = json!("12345678");
    raw["sources"].as_array_mut().unwrap().push(source);
    for p in raw["placeables"].as_array_mut().unwrap() {
        if matches!(p["id"].as_str(), Some("blk_brick" | "furn_bench_2x1x1")) {
            p["verification"]["level"] = json!("hardware_l4");
            p["provenance"]["source_id"] = json!("test-hw");
        }
    }
    Catalog::from_json_str(&raw.to_string()).unwrap()
}

fn assert_recorded(outcome: PlacementOutcome) {
    assert!(
        matches!(outcome, PlacementOutcome::Recorded { .. }),
        "expected PlacementOutcome::Recorded, got {outcome:?}"
    );
}

fn confirmed_evidence(
    action_id: u64,
    confirmed_at: u64,
    valid_until: Option<u64>,
) -> ConfirmedPlacementEvidence {
    ConfirmedPlacementEvidence::from_post_place(
        true,
        PlacementVerification::Confirmed,
        action_id,
        "loom_test_runner",
        confirmed_at,
        valid_until,
    )
    .unwrap()
}

fn vision_obs(
    at: IslandPoint,
    state: VisionCellState,
    observed_at: u64,
    valid_until: Option<u64>,
) -> VisionObservation {
    VisionObservation {
        at,
        state,
        evidence: VisionEvidence::new(
            "vision_core_test",
            Some(observed_at),
            observed_at,
            valid_until,
        )
        .unwrap(),
    }
}

fn pt(x: u32, y: u32, z: u32) -> Point {
    Point {
        width_x: x,
        height_y: y,
        depth_z: z,
    }
}

fn dims(x: u32, y: u32, z: u32) -> Dimensions {
    Dimensions {
        width_x: x,
        height_y: y,
        depth_z: z,
    }
}

#[test]
fn ground_10x10_resume_after_36_cells_and_vision_rescan_preserves_known() {
    let cat = catalog();
    let bp = ground();
    let anchor = IslandPoint::new(10, 0, 20);
    let mut island = IslandState::new("island-m1").unwrap();

    let all_bp_cells: Vec<Point> = bp.fills[0].cells().unwrap().collect();
    assert_eq!(all_bp_cells.len(), 100);

    // Mark all 100 cells empty at t=50 (valid until t=200), then place first 36 cells at t=100 (valid until t=150).
    let empty_batch: Vec<VisionObservation> = all_bp_cells
        .iter()
        .map(|p| {
            let at =
                IslandPoint::project_blueprint_point(anchor, p, bp.effective_anchor()).unwrap();
            vision_obs(at, VisionCellState::Empty, 50, Some(200))
        })
        .collect();
    island.apply_vision_batch(&empty_batch).unwrap();

    for (idx, p) in all_bp_cells.iter().take(36).enumerate() {
        let at = IslandPoint::project_blueprint_point(anchor, p, bp.effective_anchor()).unwrap();
        assert_recorded(
            island
                .record_confirmed_placement(
                    &cat,
                    ConfirmedPlacement {
                        entity_id: format!("brick-{idx}"),
                        placeable_id: "blk_brick".into(),
                        at,
                        rotation_deg: RotationDeg::D0,
                        paint: vec![],
                        evidence: confirmed_evidence((idx + 1) as u64, 100, Some(150)),
                    },
                )
                .unwrap(),
        );
    }

    // Re-project at t=120: 36 satisfied, 64 buildable.
    let candidate = OperationCandidate::project(&bp, &cat, &island, anchor, 120).unwrap();
    assert_eq!(candidate.capability().level, CapabilityLevel::OfflineSample);
    assert_eq!(candidate.summary().satisfied, 36);
    assert_eq!(candidate.summary().buildable, 64);
    assert_eq!(candidate.summary().needs_verification, 0);
    assert_eq!(candidate.summary().conflict, 0);

    let ctx = ExecutionContext {
        blueprint: &bp,
        catalog: &cat,
        island: &island,
        placement_anchor: anchor,
        logical_time: 120,
    };
    let exec = candidate
        .authorize(ExecutionTarget::OfflineSimulation, &ctx)
        .unwrap();
    assert_eq!(exec.operations().len(), 64);
    let satisfied_pts: BTreeSet<IslandPoint> = candidate.satisfied_cells().map(|c| c.at).collect();
    assert!(
        exec.operations()
            .iter()
            .all(|op| !satisfied_pts.contains(&op.at))
    );
    assert_eq!(
        candidate
            .authorize(ExecutionTarget::Hardware, &ctx)
            .unwrap_err()
            .code,
        StateCode::OfflineSampleHardwareForbidden.as_str()
    );

    // Apply a full-grid vision scan saying "Occupied" with a LATER validity (t=130..300)
    // and also an "Unknown" scan at t=140..400: first 36 must stay OccupiedKnown & Satisfied,
    // and their valid_until MUST NOT be refreshed past 150.
    let occupied_scan: Vec<VisionObservation> = all_bp_cells
        .iter()
        .map(|p| {
            let at =
                IslandPoint::project_blueprint_point(anchor, p, bp.effective_anchor()).unwrap();
            vision_obs(at, VisionCellState::Occupied, 130, Some(300))
        })
        .collect();
    island.apply_vision_batch(&occupied_scan).unwrap();

    let first_pt =
        IslandPoint::project_blueprint_point(anchor, &all_bp_cells[0], bp.effective_anchor())
            .unwrap();
    let unknown_on_first = vision_obs(first_pt, VisionCellState::Unknown, 140, Some(400));
    let rev_before_unknown = island.revision();
    island
        .apply_vision_observation(unknown_on_first.clone())
        .unwrap();
    // Strictly newer skipped Unknown advances per-cell watermark (bumping revision) without
    // modifying OccupiedKnown or refreshing its placement valid_until.
    assert_eq!(island.latest_evidence_at(first_pt), Some(140));
    assert_eq!(island.revision(), rev_before_unknown + 1);
    // Re-delivering an equal-or-older Unknown does not advance watermark or revision.
    let rev_after_unknown = island.revision();
    island.apply_vision_observation(unknown_on_first).unwrap();
    assert_eq!(island.revision(), rev_after_unknown);

    let after_scan = OperationCandidate::project(&bp, &cat, &island, anchor, 145).unwrap();
    assert_eq!(after_scan.summary().satisfied, 36);
    assert_eq!(after_scan.summary().conflict, 64);
    assert!(
        after_scan
            .satisfied_cells()
            .all(|c| satisfied_pts.contains(&c.at))
    );

    // Advance logical time to 151 (> original 150, still <= vision scan's 300/400):
    // all 36 OccupiedKnown cells must now expire into NeedsVerification.
    let expired = OperationCandidate::project(&bp, &cat, &island, anchor, 151).unwrap();
    assert_eq!(expired.summary().satisfied, 0);
    assert_eq!(expired.summary().needs_verification, 36);
    assert_eq!(expired.summary().conflict, 64);
    assert!(
        expired
            .needs_verification_cells()
            .all(|c| c.reason == ProjectionReasonCode::EvidenceExpired)
    );

    // Vision explicitly observes cell 0 as Empty -> it must no longer count as Satisfied.
    let first_pt =
        IslandPoint::project_blueprint_point(anchor, &all_bp_cells[0], bp.effective_anchor())
            .unwrap();
    island
        .apply_vision_observation(vision_obs(first_pt, VisionCellState::Empty, 146, Some(250)))
        .unwrap();
    let after_empty = OperationCandidate::project(&bp, &cat, &island, anchor, 146).unwrap();
    assert_eq!(after_empty.summary().satisfied, 35);
    assert_eq!(after_empty.summary().buildable, 1);
    assert_eq!(after_empty.buildable_cells().next().unwrap().at, first_pt);
}

#[test]
fn evidence_source_gates_and_vision_type_cannot_construct_occupied_known() {
    // Exhaustive match proves VisionCellState has only Unknown, Empty, Occupied (no OccupiedKnown).
    for state in [
        VisionCellState::Unknown,
        VisionCellState::Empty,
        VisionCellState::Occupied,
    ] {
        let _ = match state {
            VisionCellState::Unknown => 0,
            VisionCellState::Empty => 1,
            VisionCellState::Occupied => 2,
        };
    }

    for (placed_by_software, verification) in [
        (false, PlacementVerification::Confirmed),
        (true, PlacementVerification::Unconfirmed),
        (true, PlacementVerification::Failed),
        (false, PlacementVerification::Failed),
    ] {
        let err = ConfirmedPlacementEvidence::from_post_place(
            placed_by_software,
            verification,
            1,
            "runner",
            10,
            Some(50),
        )
        .unwrap_err();
        assert_eq!(err.code, StateCode::PlacementNotConfirmed.as_str());
    }

    assert_eq!(
        ConfirmedPlacementEvidence::from_post_place(
            true,
            PlacementVerification::Confirmed,
            0,
            "runner",
            10,
            Some(50),
        )
        .unwrap_err()
        .code,
        StateCode::InvalidEvidence.as_str()
    );
    assert_eq!(
        ConfirmedPlacementEvidence::from_post_place(
            true,
            PlacementVerification::Confirmed,
            1,
            "runner",
            50,
            Some(49),
        )
        .unwrap_err()
        .code,
        StateCode::InvalidEvidence.as_str()
    );
    assert_eq!(
        ConfirmedPlacementEvidence::from_post_place(
            true,
            PlacementVerification::Confirmed,
            1,
            "https://example.invalid",
            10,
            Some(50),
        )
        .unwrap_err()
        .code,
        StateCode::RedlineUrlMedia.as_str()
    );
}

#[test]
fn multi_cell_entity_atomic_write_invalidation_and_attribute_conflicts() {
    let cat = catalog();
    let bp = benches();
    let anchor = IslandPoint::new(0, 0, 0);
    let mut island = IslandState::new("island-furniture").unwrap();

    // bench-0 in example is at (1,0,1) with anchor (1,0,1), so projected anchor is (0,0,0), size 2x1x1.
    let cell_a = IslandPoint::new(0, 0, 0);
    let cell_b = IslandPoint::new(1, 0, 0);

    // Record bench-0 atomically.
    assert_recorded(
        island
            .record_confirmed_placement(
                &cat,
                ConfirmedPlacement {
                    entity_id: "placed-bench-0".into(),
                    placeable_id: "furn_bench_2x1x1".into(),
                    at: cell_a,
                    rotation_deg: RotationDeg::D0,
                    // Case-insensitive hex color matches #266C68.
                    paint: vec![Paint {
                        part: 1,
                        color: Some("#266c68".into()),
                        pattern: None,
                    }],
                    evidence: confirmed_evidence(1, 10, Some(100)),
                },
            )
            .unwrap(),
    );

    match (island.cell(cell_a), island.cell(cell_b)) {
        (CellState::OccupiedKnown(a), CellState::OccupiedKnown(b)) => {
            assert_eq!(a.entity_id, "placed-bench-0");
            assert_eq!(b.entity_id, "placed-bench-0");
            assert_eq!(a.cells, vec![cell_a, cell_b]);
        }
        other => panic!("expected both cells OccupiedKnown, got {other:?}"),
    }

    // Attempt overlapping placement at cell_b -> must fail atomically with revision unchanged.
    let snapshot = island.clone();
    let err = island
        .record_confirmed_placement(
            &cat,
            ConfirmedPlacement {
                entity_id: "overlap-bench".into(),
                placeable_id: "furn_bench_2x1x1".into(),
                at: cell_b,
                rotation_deg: RotationDeg::D0,
                paint: vec![],
                evidence: confirmed_evidence(2, 11, Some(100)),
            },
        )
        .unwrap_err();
    assert_eq!(err.code, StateCode::CellAlreadyOccupied.as_str());
    assert_eq!(island, snapshot);

    // Project: bench-0 cells are Satisfied (case-insensitive paint match).
    let cand = OperationCandidate::project(&bp, &cat, &island, anchor, 50).unwrap();
    for pt in [cell_a, cell_b] {
        let cell = cand.cells().iter().find(|c| c.at == pt).unwrap();
        assert_eq!(cell.classification, CellClassification::Satisfied);
        assert_eq!(cell.reason, ProjectionReasonCode::OccupiedKnownMatches);
    }

    // Vision sees ONLY cell_a as Empty -> whole entity invalidates; cell_a=Empty, cell_b=Unknown.
    island
        .apply_vision_observation(vision_obs(cell_a, VisionCellState::Empty, 60, Some(120)))
        .unwrap();
    assert!(island.entity("placed-bench-0").is_none());
    assert!(matches!(island.cell(cell_a), CellState::Empty { .. }));
    assert_eq!(island.cell(cell_b), CellState::Unknown { evidence: None });

    // Multi-cell bench with one Empty and one Unknown must NOT report cell_a as Buildable.
    let partial = OperationCandidate::project(&bp, &cat, &island, anchor, 65).unwrap();
    let pa = partial.cells().iter().find(|c| c.at == cell_a).unwrap();
    let pb = partial.cells().iter().find(|c| c.at == cell_b).unwrap();
    assert_eq!(pa.classification, CellClassification::NeedsVerification);
    assert_eq!(
        pa.reason,
        ProjectionReasonCode::EntityFootprintNeedsVerification
    );
    assert_eq!(pb.classification, CellClassification::NeedsVerification);
    assert_eq!(pb.reason, ProjectionReasonCode::CellUnknown);

    // A delayed Empty at or before confirmed_at cannot revoke OccupiedKnown.
    for observed_at in [15, 20] {
        let mut late = IslandState::new("late-known").unwrap();
        assert_recorded(
            late.record_confirmed_placement(
                &cat,
                ConfirmedPlacement {
                    entity_id: "late-bench".into(),
                    placeable_id: "furn_bench_2x1x1".into(),
                    at: cell_a,
                    rotation_deg: RotationDeg::D0,
                    paint: vec![Paint {
                        part: 1,
                        color: Some("#266c68".into()),
                        pattern: None,
                    }],
                    evidence: confirmed_evidence(1, 20, Some(100)),
                },
            )
            .unwrap(),
        );
        let revision = late.revision();
        late.apply_vision_observation(vision_obs(
            cell_a,
            VisionCellState::Empty,
            observed_at,
            Some(100),
        ))
        .unwrap();
        assert_eq!(late.revision(), revision);
        assert!(late.entity("late-bench").is_some());
        assert!(matches!(late.cell(cell_a), CellState::OccupiedKnown(_)));
        let protected = OperationCandidate::project(&bp, &cat, &late, anchor, 50).unwrap();
        assert_eq!(
            protected
                .cells()
                .iter()
                .find(|cell| cell.at == cell_a)
                .unwrap()
                .classification,
            CellClassification::Satisfied
        );
    }

    // Batch order independence when Empty invalidates a multi-cell entity and sibling sees Occupied.
    let mut order_1 = IslandState::new("order-check").unwrap();
    let mut order_2 = IslandState::new("order-check").unwrap();
    for state in [&mut order_1, &mut order_2] {
        assert_recorded(
            state
                .record_confirmed_placement(
                    &cat,
                    ConfirmedPlacement {
                        entity_id: "b0".into(),
                        placeable_id: "furn_bench_2x1x1".into(),
                        at: cell_a,
                        rotation_deg: RotationDeg::D0,
                        paint: vec![],
                        evidence: confirmed_evidence(1, 10, Some(100)),
                    },
                )
                .unwrap(),
        );
    }
    let obs_empty = vision_obs(cell_a, VisionCellState::Empty, 20, Some(100));
    let obs_occ = vision_obs(cell_b, VisionCellState::Occupied, 20, Some(100));
    order_1
        .apply_vision_batch(&[obs_empty.clone(), obs_occ.clone()])
        .unwrap();
    order_2.apply_vision_batch(&[obs_occ, obs_empty]).unwrap();
    assert_eq!(order_1, order_2);
    assert!(matches!(order_1.cell(cell_a), CellState::Empty { .. }));
    assert!(matches!(
        order_1.cell(cell_b),
        CellState::OccupiedUnknown { .. }
    ));

    for (state, at) in [
        (VisionCellState::Empty, 15),
        (VisionCellState::Empty, 20),
        (VisionCellState::Unknown, 25),
        (VisionCellState::Occupied, 20),
    ] {
        let mut batch_state = IslandState::new("batch-companion").unwrap();
        assert_recorded(
            batch_state
                .record_confirmed_placement(
                    &cat,
                    ConfirmedPlacement {
                        entity_id: "b0".into(),
                        placeable_id: "furn_bench_2x1x1".into(),
                        at: cell_a,
                        rotation_deg: RotationDeg::D0,
                        paint: vec![],
                        evidence: confirmed_evidence(1, 20, Some(100)),
                    },
                )
                .unwrap(),
        );
        batch_state
            .apply_vision_batch(&[
                vision_obs(cell_a, VisionCellState::Empty, 25, Some(100)),
                vision_obs(cell_b, state, at, Some(100)),
            ])
            .unwrap();
        assert!(batch_state.entity("b0").is_none());
        match (state, at) {
            (VisionCellState::Empty, 15 | 20) => {
                assert!(matches!(
                    batch_state.cell(cell_b),
                    CellState::Unknown { evidence: None }
                ))
            }
            (VisionCellState::Unknown, _) => {
                assert!(matches!(
                    batch_state.cell(cell_b),
                    CellState::Unknown { evidence: Some(_) }
                ))
            }
            (VisionCellState::Occupied, _) => {
                assert!(matches!(
                    batch_state.cell(cell_b),
                    CellState::OccupiedUnknown { .. }
                ))
            }
            _ => unreachable!(),
        }
    }

    // Older evidence never downgrades newer occupancy; equal timestamps are
    // conservative ties as well.
    let mut ordering = IslandState::new("vision-ordering").unwrap();
    ordering
        .apply_vision_observation(vision_obs(cell_a, VisionCellState::Occupied, 25, Some(100)))
        .unwrap();
    ordering
        .apply_vision_observation(vision_obs(cell_a, VisionCellState::Empty, 12, Some(100)))
        .unwrap();
    assert!(matches!(
        ordering.cell(cell_a),
        CellState::OccupiedUnknown { evidence } if evidence.observed_at == 25
    ));
    ordering
        .apply_vision_observation(vision_obs(cell_a, VisionCellState::Empty, 25, Some(100)))
        .unwrap();
    assert!(matches!(
        ordering.cell(cell_a),
        CellState::OccupiedUnknown { .. }
    ));

    let mut tie_a = IslandState::new("tie-a").unwrap();
    tie_a
        .apply_vision_observation(vision_obs(cell_a, VisionCellState::Empty, 40, Some(100)))
        .unwrap();
    tie_a
        .apply_vision_observation(vision_obs(cell_a, VisionCellState::Unknown, 40, Some(100)))
        .unwrap();
    assert!(matches!(
        tie_a.cell(cell_a),
        CellState::Unknown { evidence: Some(e) } if e.observed_at == 40
    ));
    let rev = tie_a.revision();
    tie_a
        .apply_vision_observation(vision_obs(cell_a, VisionCellState::Unknown, 40, Some(90)))
        .unwrap();
    assert_eq!(tie_a.revision(), rev);
    let mut tie_b = IslandState::new("tie-b").unwrap();
    tie_b
        .apply_vision_observation(vision_obs(cell_a, VisionCellState::Unknown, 40, Some(100)))
        .unwrap();
    tie_b
        .apply_vision_observation(vision_obs(cell_a, VisionCellState::Empty, 40, Some(100)))
        .unwrap();
    assert!(matches!(tie_b.cell(cell_a), CellState::Unknown { .. }));

    // Conflict causes: wrong placeable, wrong rotation, wrong paint, shifted anchor, must_be_empty.
    let mut conflict_island = IslandState::new("conflicts").unwrap();
    // bench-0 at (0,0,0) D0 paint #266C68 -> place wrong placeable at (0,0,0)
    assert_recorded(
        conflict_island
            .record_confirmed_placement(
                &cat,
                ConfirmedPlacement {
                    entity_id: "wrong-mat".into(),
                    placeable_id: "blk_brick".into(),
                    at: cell_a,
                    rotation_deg: RotationDeg::D0,
                    paint: vec![],
                    evidence: confirmed_evidence(1, 10, Some(100)),
                },
            )
            .unwrap(),
    );
    // bench-1 in example is at bp (3,0,1) -> projected (2,0,0) D90 paint #DF913C -> place D270 (same 1x1x2 footprint, wrong rotation!)
    assert_recorded(
        conflict_island
            .record_confirmed_placement(
                &cat,
                ConfirmedPlacement {
                    entity_id: "wrong-rot".into(),
                    placeable_id: "furn_bench_2x1x1".into(),
                    at: IslandPoint::new(2, 0, 0),
                    rotation_deg: RotationDeg::D270,
                    paint: vec![Paint {
                        part: 1,
                        color: Some("#DF913C".into()),
                        pattern: None,
                    }],
                    evidence: confirmed_evidence(2, 10, Some(100)),
                },
            )
            .unwrap(),
    );
    // bench-2 at bp (1,0,3) -> projected (0,0,2) D180 paint #463874 -> place wrong paint #000000
    assert_recorded(
        conflict_island
            .record_confirmed_placement(
                &cat,
                ConfirmedPlacement {
                    entity_id: "wrong-paint".into(),
                    placeable_id: "furn_bench_2x1x1".into(),
                    at: IslandPoint::new(0, 0, 2),
                    rotation_deg: RotationDeg::D180,
                    paint: vec![Paint {
                        part: 1,
                        color: Some("#000000".into()),
                        pattern: None,
                    }],
                    evidence: confirmed_evidence(3, 10, Some(100)),
                },
            )
            .unwrap(),
    );
    // bench-3 at bp (3,0,3) -> projected (2,0,2) D270 paint #AB4E41 -> place shifted at (2,0,3) D270
    assert_recorded(
        conflict_island
            .record_confirmed_placement(
                &cat,
                ConfirmedPlacement {
                    entity_id: "shifted-bench".into(),
                    placeable_id: "furn_bench_2x1x1".into(),
                    at: IslandPoint::new(2, 0, 3),
                    rotation_deg: RotationDeg::D270,
                    paint: vec![Paint {
                        part: 1,
                        color: Some("#AB4E41".into()),
                        pattern: None,
                    }],
                    evidence: confirmed_evidence(4, 10, Some(100)),
                },
            )
            .unwrap(),
    );
    // must_be_empty zone in benches example is bp x=5, z=0..6 -> projected x=4, z=-1..5
    conflict_island
        .apply_vision_batch(&[
            vision_obs(
                IslandPoint::new(4, 0, -1),
                VisionCellState::Empty,
                10,
                Some(100),
            ),
            vision_obs(
                IslandPoint::new(4, 0, 0),
                VisionCellState::Occupied,
                10,
                Some(100),
            ),
            vision_obs(
                IslandPoint::new(4, 0, 1),
                VisionCellState::Empty,
                10,
                Some(20),
            ),
        ])
        .unwrap();
    assert_recorded(
        conflict_island
            .record_confirmed_placement(
                &cat,
                ConfirmedPlacement {
                    entity_id: "in-empty-zone".into(),
                    placeable_id: "blk_brick".into(),
                    at: IslandPoint::new(4, 0, 2),
                    rotation_deg: RotationDeg::D0,
                    paint: vec![],
                    evidence: confirmed_evidence(5, 10, Some(100)),
                },
            )
            .unwrap(),
    );

    let report = OperationCandidate::project(&bp, &cat, &conflict_island, anchor, 50).unwrap();
    let by_pt = |p: IslandPoint| report.cells().iter().find(|c| c.at == p).unwrap();
    assert_eq!(
        by_pt(cell_a).reason,
        ProjectionReasonCode::PlaceableMismatch
    );
    assert_eq!(
        by_pt(IslandPoint::new(2, 0, 0)).reason,
        ProjectionReasonCode::RotationMismatch
    );
    assert_eq!(
        by_pt(IslandPoint::new(0, 0, 2)).reason,
        ProjectionReasonCode::PaintMismatch
    );
    assert_eq!(
        by_pt(IslandPoint::new(2, 0, 3)).reason,
        ProjectionReasonCode::PositionMismatch
    );
    assert_eq!(
        by_pt(IslandPoint::new(4, 0, -1)).classification,
        CellClassification::Satisfied
    );
    assert_eq!(
        by_pt(IslandPoint::new(4, 0, -1)).reason,
        ProjectionReasonCode::MustBeEmptySatisfied
    );
    assert_eq!(
        by_pt(IslandPoint::new(4, 0, 0)).reason,
        ProjectionReasonCode::MustBeEmptyOccupiedUnknown
    );
    assert_eq!(
        by_pt(IslandPoint::new(4, 0, 1)).classification,
        CellClassification::NeedsVerification
    );
    assert_eq!(
        by_pt(IslandPoint::new(4, 0, 1)).reason,
        ProjectionReasonCode::EvidenceExpired
    );
    assert_eq!(
        by_pt(IslandPoint::new(4, 0, 2)).reason,
        ProjectionReasonCode::MustBeEmptyOccupiedKnown
    );
    assert_eq!(
        by_pt(IslandPoint::new(4, 0, 3)).classification,
        CellClassification::NeedsVerification
    );
    assert_eq!(
        by_pt(IslandPoint::new(4, 0, 3)).reason,
        ProjectionReasonCode::CellUnknown
    );
}

#[test]
fn four_context_bindings_and_landmark_recalibration_invalidate_candidates() {
    let cat = hardware_catalog();
    let bp = ground();
    let anchor = IslandPoint::new(0, 0, 0);
    let mut island = IslandState::new("island-binding").unwrap();
    let empty_batch: Vec<_> = bp.fills[0]
        .cells()
        .unwrap()
        .map(|p| {
            let at =
                IslandPoint::project_blueprint_point(anchor, &p, bp.effective_anchor()).unwrap();
            vision_obs(at, VisionCellState::Empty, 10, Some(200))
        })
        .collect();
    island.apply_vision_batch(&empty_batch).unwrap();

    let candidate = OperationCandidate::project(&bp, &cat, &island, anchor, 50).unwrap();
    let base_ctx = ExecutionContext {
        blueprint: &bp,
        catalog: &cat,
        island: &island,
        placement_anchor: anchor,
        logical_time: 50,
    };
    candidate.verify_binding(&base_ctx).unwrap();
    let mut backwards_ctx = base_ctx;
    backwards_ctx.logical_time = 49;
    assert_eq!(
        candidate.verify_binding(&backwards_ctx).unwrap_err().code,
        StateCode::CandidateTimeRegression.as_str()
    );
    let mut expired_ctx = base_ctx;
    expired_ctx.logical_time = 201;
    assert_eq!(
        candidate.verify_binding(&expired_ctx).unwrap_err().code,
        StateCode::CandidateEvidenceExpired.as_str()
    );
    let mut at_expiry_ctx = base_ctx;
    at_expiry_ctx.logical_time = 200;
    candidate.verify_binding(&at_expiry_ctx).unwrap();
    let exec = candidate
        .authorize(ExecutionTarget::Hardware, &base_ctx)
        .unwrap();
    assert_eq!(exec.operations().len(), 100);
    let mut fork = IslandState::new("island-binding").unwrap();
    let occupied_batch: Vec<_> = empty_batch
        .iter()
        .map(|obs| {
            vision_obs(
                obs.at,
                VisionCellState::Occupied,
                obs.evidence.observed_at,
                obs.evidence.valid_until,
            )
        })
        .collect();
    fork.apply_vision_batch(&occupied_batch).unwrap();
    assert_eq!(fork.revision(), island.revision());
    assert_eq!(fork.island_id(), island.island_id());
    assert_ne!(fork.content_digest(), island.content_digest());
    let fork_ctx = ExecutionContext {
        island: &fork,
        ..base_ctx
    };
    assert_eq!(
        candidate.verify_binding(&fork_ctx).unwrap_err().code,
        StateCode::IslandDigestMismatch.as_str()
    );
    assert_eq!(
        candidate
            .authorize(ExecutionTarget::Hardware, &fork_ctx)
            .unwrap_err()
            .code,
        StateCode::IslandDigestMismatch.as_str()
    );
    assert_eq!(
        exec.verify_binding(&fork_ctx).unwrap_err().code,
        StateCode::IslandDigestMismatch.as_str()
    );
    assert_eq!(
        exec.verify_binding(&backwards_ctx).unwrap_err().code,
        StateCode::CandidateTimeRegression.as_str()
    );
    assert_eq!(
        candidate
            .authorize(ExecutionTarget::Hardware, &backwards_ctx)
            .unwrap_err()
            .code,
        StateCode::CandidateTimeRegression.as_str()
    );
    exec.verify_binding(&at_expiry_ctx).unwrap();
    assert_eq!(
        exec.verify_binding(&expired_ctx).unwrap_err().code,
        StateCode::CandidateEvidenceExpired.as_str()
    );

    // 1a. Island revision changes via landmark recalibration (even at same coordinates).
    let mut recalibrated = island.clone();
    let r1 = recalibrated
        .calibrate_landmark(LandmarkAnchor {
            landmark_id: "plaza-east".into(),
            label: "East Plaza Marker".into(),
            position: IslandPoint::new(-5, 0, 12),
            calibrated_at: 60,
        })
        .unwrap();
    assert_eq!(r1, island.revision() + 1);
    let r2 = recalibrated
        .calibrate_landmark(LandmarkAnchor {
            landmark_id: "plaza-east".into(),
            label: "East Plaza Marker".into(),
            position: IslandPoint::new(-5, 0, 12),
            calibrated_at: 61,
        })
        .unwrap();
    assert_eq!(r2, r1 + 1);
    assert_ne!(island.content_digest(), recalibrated.content_digest());
    let rev_ctx = ExecutionContext {
        island: &recalibrated,
        ..base_ctx
    };
    assert_eq!(
        candidate.verify_binding(&rev_ctx).unwrap_err().code,
        StateCode::IslandRevisionMismatch.as_str()
    );
    assert_eq!(
        exec.verify_binding(&rev_ctx).unwrap_err().code,
        StateCode::IslandRevisionMismatch.as_str()
    );

    // 1b. Different island_id with same revision.
    let mut other_island = IslandState::new("island-other").unwrap();
    other_island.apply_vision_batch(&empty_batch).unwrap();
    assert_eq!(other_island.revision(), island.revision());
    assert_eq!(
        candidate
            .verify_binding(&ExecutionContext {
                island: &other_island,
                ..base_ctx
            })
            .unwrap_err()
            .code,
        StateCode::IslandIdMismatch.as_str()
    );

    // 2. Blueprint content changes.
    let mut changed_bp = bp.clone();
    changed_bp.anchor = Some(pt(0, 0, 0));
    assert_ne!(changed_bp.content_digest(), bp.content_digest());
    assert_eq!(
        candidate
            .verify_binding(&ExecutionContext {
                blueprint: &changed_bp,
                ..base_ctx
            })
            .unwrap_err()
            .code,
        StateCode::BlueprintDigestMismatch.as_str()
    );

    // 3a. Catalog ID changes.
    let mut raw_cat: Value = serde_json::to_value(&cat).unwrap();
    raw_cat["catalog_id"] = json!("pokopia-renamed");
    let cat_id_changed = Catalog::from_json_str(&raw_cat.to_string()).unwrap();
    assert_eq!(
        candidate
            .verify_binding(&ExecutionContext {
                catalog: &cat_id_changed,
                ..base_ctx
            })
            .unwrap_err()
            .code,
        StateCode::CatalogIdMismatch.as_str()
    );

    // 3b. Catalog version changes.
    let mut raw_cat: Value = serde_json::to_value(&cat).unwrap();
    raw_cat["catalog_version"] = json!("2.0.0-sample");
    let cat_ver_changed = Catalog::from_json_str(&raw_cat.to_string()).unwrap();
    assert_eq!(
        candidate
            .verify_binding(&ExecutionContext {
                catalog: &cat_ver_changed,
                ..base_ctx
            })
            .unwrap_err()
            .code,
        StateCode::CatalogVersionMismatch.as_str()
    );

    // 3c. Catalog content changes with IDENTICAL catalog_id and catalog_version.
    let mut raw_cat: Value = serde_json::to_value(&cat).unwrap();
    raw_cat["items"][0]["names"]["zh"] = json!("改动后的名称");
    let cat_digest_changed = Catalog::from_json_str(&raw_cat.to_string()).unwrap();
    assert_eq!(cat_digest_changed.catalog_id, cat.catalog_id);
    assert_eq!(cat_digest_changed.catalog_version, cat.catalog_version);
    assert_ne!(cat_digest_changed.content_digest(), cat.content_digest());
    assert_eq!(
        candidate
            .verify_binding(&ExecutionContext {
                catalog: &cat_digest_changed,
                ..base_ctx
            })
            .unwrap_err()
            .code,
        StateCode::CatalogDigestMismatch.as_str()
    );

    // 4. Placement anchor changes.
    assert_eq!(
        candidate
            .verify_binding(&ExecutionContext {
                placement_anchor: IslandPoint::new(1, 0, 0),
                ..base_ctx
            })
            .unwrap_err()
            .code,
        StateCode::PlacementAnchorMismatch.as_str()
    );
}

#[test]
fn seeded_vision_delivery_order_is_conservative_and_commutative() {
    let cat = catalog();
    let a = IslandPoint::new(0, 0, 0);
    let b = IslandPoint::new(1, 0, 0);
    let c = IslandPoint::new(10, 0, 0);
    for seed in 0..200u64 {
        let confirmed_at = 20;
        let incoming_at = match seed % 3 {
            0 => 15,
            1 => 20,
            _ => 25,
        };
        let mut left = IslandState::new(format!("vision-left-{seed}")).unwrap();
        let mut right = IslandState::new(format!("vision-right-{seed}")).unwrap();
        for state in [&mut left, &mut right] {
            assert_recorded(
                state
                    .record_confirmed_placement(
                        &cat,
                        ConfirmedPlacement {
                            entity_id: "entity".into(),
                            placeable_id: "furn_bench_2x1x1".into(),
                            at: a,
                            rotation_deg: RotationDeg::D0,
                            paint: vec![Paint {
                                part: 1,
                                color: Some("#266c68".into()),
                                pattern: None,
                            }],
                            evidence: confirmed_evidence(1, confirmed_at, Some(100)),
                        },
                    )
                    .unwrap(),
            );
            state
                .apply_vision_observation(vision_obs(c, VisionCellState::Empty, 30, Some(100)))
                .unwrap();
        }
        let first = vision_obs(a, VisionCellState::Empty, incoming_at, Some(100));
        let sibling = vision_obs(b, VisionCellState::Unknown, incoming_at, Some(100));
        let stale_nonknown = vision_obs(c, VisionCellState::Unknown, 20, Some(100));
        left.apply_vision_batch(&[first.clone(), sibling.clone(), stale_nonknown.clone()])
            .unwrap();
        right
            .apply_vision_batch(&[stale_nonknown, sibling, first])
            .unwrap();
        assert_eq!(
            left.cell(a),
            right.cell(a),
            "seed {seed}: known cell order mismatch"
        );
        assert_eq!(
            left.cell(b),
            right.cell(b),
            "seed {seed}: sibling order mismatch"
        );
        assert_eq!(
            left.cell(c),
            right.cell(c),
            "seed {seed}: non-known stale order mismatch"
        );
        if incoming_at <= confirmed_at {
            assert!(
                left.entity("entity").is_some(),
                "seed {seed}: stale Empty revoked entity"
            );
        } else {
            assert!(
                left.entity("entity").is_none(),
                "seed {seed}: fresh Empty did not revoke entity"
            );
            assert!(matches!(
                left.cell(b),
                CellState::Unknown { evidence: Some(_) }
            ));
        }
        assert!(matches!(left.cell(c), CellState::Empty { .. }));
    }
}

#[test]
fn projection_enforces_configured_cell_limit() {
    let bp = ground();
    let cat = catalog();
    let island = IslandState::new("projection-limit").unwrap();
    let err = OperationCandidate::project_with_limits(
        &bp,
        &cat,
        &island,
        IslandPoint::new(0, 0, 0),
        1,
        ProjectionLimits { max_cells: 10 },
    )
    .unwrap_err();
    assert_eq!(err.code, StateCode::ProjectionLimitExceeded.as_str());
    let exact = OperationCandidate::project_with_limits(
        &bp,
        &cat,
        &island,
        IslandPoint::new(0, 0, 0),
        1,
        ProjectionLimits { max_cells: 100 },
    )
    .unwrap();
    assert_eq!(exact.checked_cell_count(), 100);
    assert_eq!(exact.summary().total(), 100);
    assert_eq!(
        OperationCandidate::project_with_limits(
            &bp,
            &cat,
            &island,
            IslandPoint::new(0, 0, 0),
            1,
            ProjectionLimits { max_cells: 99 },
        )
        .unwrap_err()
        .code,
        StateCode::ProjectionLimitExceeded.as_str()
    );

    let mut overlap = ground();
    overlap.bounds = GridBox {
        min: pt(0, 0, 0),
        size: dims(1, 1, 1),
    };
    overlap.fills.clear();
    overlap.entities.clear();
    overlap.zones = vec![
        Zone {
            kind: ZoneKind::MustBeEmpty,
            bounds: overlap.bounds.clone(),
        },
        Zone {
            kind: ZoneKind::MustBeEmpty,
            bounds: overlap.bounds.clone(),
        },
    ];
    let overlap_candidate = OperationCandidate::project_with_limits(
        &overlap,
        &cat,
        &island,
        IslandPoint::new(0, 0, 0),
        1,
        ProjectionLimits { max_cells: 2 },
    )
    .unwrap();
    assert_eq!(overlap_candidate.checked_cell_count(), 2);
    assert!(overlap_candidate.summary().total() < overlap_candidate.checked_cell_count());

    let mut huge = bp.clone();
    huge.bounds.size = dims(100_000, 1, 100_000);
    huge.fills[0].bounds = huge.bounds.clone();
    assert_eq!(
        OperationCandidate::project_with_limits(
            &huge,
            &cat,
            &island,
            IslandPoint::new(0, 0, 0),
            1,
            ProjectionLimits::default(),
        )
        .unwrap_err()
        .code,
        StateCode::ProjectionLimitExceeded.as_str()
    );
    huge.bounds.size = dims(u32::MAX, u32::MAX, u32::MAX);
    huge.fills[0].bounds = huge.bounds.clone();
    assert_eq!(
        OperationCandidate::project_with_limits(
            &huge,
            &cat,
            &island,
            IslandPoint::new(0, 0, 0),
            1,
            ProjectionLimits::default(),
        )
        .unwrap_err()
        .code,
        StateCode::ProjectionLimitExceeded.as_str()
    );

    let mut mismatch = benches();
    mismatch.catalog_ref.catalog_id = "other-catalog".into();
    assert_eq!(
        OperationCandidate::project_with_limits(
            &mismatch,
            &cat,
            &island,
            IslandPoint::new(0, 0, 0),
            1,
            ProjectionLimits { max_cells: 0 },
        )
        .unwrap_err()
        .code,
        StateCode::ProjectionLimitExceeded.as_str()
    );
}

#[test]
fn capability_levels_enforce_view_only_and_offline_sample_gates() {
    let cat = catalog();
    let hw_cat = hardware_catalog();
    let anchor = IslandPoint::new(0, 0, 0);
    let mut island = IslandState::new("island-cap").unwrap();
    for z in 0..10i64 {
        for x in 0..10i64 {
            island
                .apply_vision_observation(vision_obs(
                    IslandPoint::new(x, 0, z),
                    VisionCellState::Empty,
                    10,
                    Some(200),
                ))
                .unwrap();
        }
    }

    // ViewOnly via unverified extension -> projectable for inspection, NEVER executable.
    let mut view_only_bp = benches();
    view_only_bp.entities[0].support_entity_uid = Some("bench-1".into());
    let vo_cand = OperationCandidate::project(&view_only_bp, &hw_cat, &island, anchor, 50).unwrap();
    assert_eq!(vo_cand.capability().level, CapabilityLevel::ViewOnly);
    let vo_ctx = ExecutionContext {
        blueprint: &view_only_bp,
        catalog: &hw_cat,
        island: &island,
        placement_anchor: anchor,
        logical_time: 50,
    };
    assert_eq!(
        vo_cand
            .authorize(ExecutionTarget::OfflineSimulation, &vo_ctx)
            .unwrap_err()
            .code,
        StateCode::ViewOnlyNotExecutable.as_str()
    );
    assert_eq!(
        vo_cand
            .authorize(ExecutionTarget::Hardware, &vo_ctx)
            .unwrap_err()
            .code,
        StateCode::ViewOnlyNotExecutable.as_str()
    );

    // ViewOnly via catalog_ref mismatch -> projectable for inspection, NEVER executable.
    let mut mismatched = ground();
    mismatched.catalog_ref.catalog_id = "other-catalog".into();
    let mis_cand = OperationCandidate::project(&mismatched, &cat, &island, anchor, 50).unwrap();
    assert_eq!(mis_cand.capability().level, CapabilityLevel::ViewOnly);
    assert_eq!(mis_cand.summary().needs_verification, 100);
    assert!(
        mis_cand
            .needs_verification_cells()
            .all(|c| c.reason == ProjectionReasonCode::CatalogRefMismatch)
    );
    let mis_ctx = ExecutionContext {
        blueprint: &mismatched,
        catalog: &cat,
        island: &island,
        placement_anchor: anchor,
        logical_time: 50,
    };
    assert_eq!(
        mis_cand
            .authorize(ExecutionTarget::OfflineSimulation, &mis_ctx)
            .unwrap_err()
            .code,
        StateCode::ViewOnlyNotExecutable.as_str()
    );

    // OfflineSample -> allowed on OfflineSimulation, forbidden on Hardware.
    let bp = ground();
    let off_cand = OperationCandidate::project(&bp, &cat, &island, anchor, 50).unwrap();
    assert_eq!(off_cand.capability().level, CapabilityLevel::OfflineSample);
    let off_ctx = ExecutionContext {
        blueprint: &bp,
        catalog: &cat,
        island: &island,
        placement_anchor: anchor,
        logical_time: 50,
    };
    assert_eq!(
        off_cand
            .authorize(ExecutionTarget::OfflineSimulation, &off_ctx)
            .unwrap()
            .operations()
            .len(),
        100
    );
    assert_eq!(
        off_cand
            .authorize(ExecutionTarget::Hardware, &off_ctx)
            .unwrap_err()
            .code,
        StateCode::OfflineSampleHardwareForbidden.as_str()
    );

    // HardwareAutoBuild -> allowed on both OfflineSimulation and Hardware.
    let hw_cand = OperationCandidate::project(&bp, &hw_cat, &island, anchor, 50).unwrap();
    assert_eq!(
        hw_cand.capability().level,
        CapabilityLevel::HardwareAutoBuild
    );
    let hw_ctx = ExecutionContext {
        blueprint: &bp,
        catalog: &hw_cat,
        island: &island,
        placement_anchor: anchor,
        logical_time: 50,
    };
    assert_eq!(
        hw_cand
            .authorize(ExecutionTarget::Hardware, &hw_ctx)
            .unwrap()
            .operations()
            .len(),
        100
    );
}

#[test]
fn negative_coordinates_omitted_anchor_and_checked_overflow_boundaries() {
    let cat = catalog();
    let mut bp = ground();
    // Non-zero bounds.min with omitted anchor defaults anchor to bounds.min = (5, 2, 3).
    bp.bounds = GridBox {
        min: pt(5, 2, 3),
        size: dims(2, 1, 2),
    };
    bp.anchor = None;
    bp.fills[0].bounds = bp.bounds.clone();

    let neg_anchor = IslandPoint::new(-100, -5, -200);
    let island = IslandState::new("island-neg").unwrap();
    let cand = OperationCandidate::project(&bp, &cat, &island, neg_anchor, 10).unwrap();
    let coords: Vec<IslandPoint> = cand.cells().iter().map(|c| c.at).collect();
    assert_eq!(
        coords,
        vec![
            IslandPoint::new(-100, -5, -200),
            IslandPoint::new(-99, -5, -200),
            IslandPoint::new(-100, -5, -199),
            IslandPoint::new(-99, -5, -199),
        ]
    );

    // Explicit anchor inside box shifts min corner to negative offsets.
    bp.anchor = Some(pt(6, 2, 4));
    let cand_shifted =
        OperationCandidate::project(&bp, &cat, &island, IslandPoint::new(0, 0, 0), 10).unwrap();
    let shifted_coords: Vec<IslandPoint> = cand_shifted.cells().iter().map(|c| c.at).collect();
    assert_eq!(
        shifted_coords,
        vec![
            IslandPoint::new(-1, 0, -1),
            IslandPoint::new(0, 0, -1),
            IslandPoint::new(-1, 0, 0),
            IslandPoint::new(0, 0, 0),
        ]
    );

    // Exact upper/lower i64 boundaries succeed; 1 further overflows cleanly on every axis.
    // With anchor = (6,2,4) and cells in [5..=6, 2..=2, 3..=4]:
    // dx in [-1, 0], dy in [0, 0], dz in [-1, 0].
    let exact_min = IslandPoint::new(i64::MIN + 1, i64::MIN, i64::MIN + 1);
    assert!(OperationCandidate::project(&bp, &cat, &island, exact_min, 10).is_ok());

    for underflow_anchor in [
        IslandPoint::new(i64::MIN, 0, 0),
        IslandPoint::new(0, 0, i64::MIN),
    ] {
        let err =
            OperationCandidate::project(&bp, &cat, &island, underflow_anchor, 10).unwrap_err();
        assert_eq!(err.code, StateCode::CoordinateOverflow.as_str());
    }

    // Now anchor at min (5,2,3): dx in [0, 1], dy in [0, 0], dz in [0, 1].
    bp.anchor = None;
    let exact_max = IslandPoint::new(i64::MAX - 1, i64::MAX, i64::MAX - 1);
    assert!(OperationCandidate::project(&bp, &cat, &island, exact_max, 10).is_ok());
    for overflow_anchor in [
        IslandPoint::new(i64::MAX, 0, 0),
        IslandPoint::new(0, 0, i64::MAX),
    ] {
        let err = OperationCandidate::project(&bp, &cat, &island, overflow_anchor, 10).unwrap_err();
        assert_eq!(err.code, StateCode::CoordinateOverflow.as_str());
    }

    // Height axis overflow via 1x2x1 multi-cell entity (`decor_stone_dup`) in both project and record.
    let mut tall = ground();
    tall.fills.clear();
    tall.bounds = GridBox {
        min: pt(0, 0, 0),
        size: dims(1, 2, 1),
    };
    tall.entities.push(Entity {
        uid: "lantern".into(),
        placeable_id: "decor_stone_dup".into(),
        at: pt(0, 0, 0),
        rotation_deg: RotationDeg::D0,
        paint: vec![],
        attach: None,
        fine_offset: None,
        support_entity_uid: None,
    });
    assert!(
        OperationCandidate::project(
            &tall,
            &cat,
            &island,
            IslandPoint::new(0, i64::MAX - 1, 0),
            10
        )
        .is_ok()
    );
    assert_eq!(
        OperationCandidate::project(&tall, &cat, &island, IslandPoint::new(0, i64::MAX, 0), 10)
            .unwrap_err()
            .code,
        StateCode::CoordinateOverflow.as_str()
    );

    let mut state = IslandState::new("overflow-record").unwrap();
    let before = state.clone();
    let err = state
        .record_confirmed_placement(
            &cat,
            ConfirmedPlacement {
                entity_id: "tall-0".into(),
                placeable_id: "decor_stone_dup".into(),
                at: IslandPoint::new(0, i64::MAX, 0),
                rotation_deg: RotationDeg::D0,
                paint: vec![],
                evidence: confirmed_evidence(1, 10, Some(100)),
            },
        )
        .unwrap_err();
    assert_eq!(err.code, StateCode::CoordinateOverflow.as_str());
    assert_eq!(state, before);
}

#[test]
fn failed_writes_never_mutate_state_or_revision() {
    let cat = catalog();
    let mut island = IslandState::new("atomic-island").unwrap();
    island
        .apply_vision_observation(vision_obs(
            IslandPoint::new(0, 0, 0),
            VisionCellState::Empty,
            10,
            Some(100),
        ))
        .unwrap();
    let baseline = island.clone();

    // Invalid landmark id / blank label / redline / missing remove
    assert!(
        island
            .calibrate_landmark(LandmarkAnchor {
                landmark_id: "Bad Id".into(),
                label: "ok".into(),
                position: IslandPoint::new(0, 0, 0),
                calibrated_at: 20,
            })
            .is_err()
    );
    assert!(
        island
            .calibrate_landmark(LandmarkAnchor {
                landmark_id: "lm-1".into(),
                label: "   ".into(),
                position: IslandPoint::new(0, 0, 0),
                calibrated_at: 20,
            })
            .is_err()
    );
    assert!(
        island
            .calibrate_landmark(LandmarkAnchor {
                landmark_id: "lm-1".into(),
                label: "icon.png".into(),
                position: IslandPoint::new(0, 0, 0),
                calibrated_at: 20,
            })
            .is_err()
    );
    assert_eq!(
        island.remove_landmark("missing").unwrap_err().code,
        StateCode::LandmarkNotFound.as_str()
    );
    assert_eq!(island, baseline);

    // Invalid vision batch: valid first item + invalid second item (duplicate or bad expiry)
    assert_eq!(
        island
            .apply_vision_batch(&[
                vision_obs(
                    IslandPoint::new(1, 0, 0),
                    VisionCellState::Occupied,
                    20,
                    Some(100)
                ),
                vision_obs(
                    IslandPoint::new(1, 0, 0),
                    VisionCellState::Empty,
                    20,
                    Some(100)
                ),
            ])
            .unwrap_err()
            .code,
        StateCode::DuplicateObservationCell.as_str()
    );
    assert_eq!(
        island
            .apply_vision_batch(&[
                vision_obs(
                    IslandPoint::new(2, 0, 0),
                    VisionCellState::Empty,
                    20,
                    Some(100)
                ),
                VisionObservation {
                    at: IslandPoint::new(3, 0, 0),
                    state: VisionCellState::Empty,
                    evidence: VisionEvidence {
                        source: "cam".into(),
                        frame_seq: None,
                        observed_at: 50,
                        valid_until: Some(40),
                    },
                },
            ])
            .unwrap_err()
            .code,
        StateCode::InvalidEvidence.as_str()
    );
    assert_eq!(island, baseline);

    // Invalid placement: unknown placeable, disallowed rotation, invalid paint, missing invalidate
    for (placeable_id, rotation_deg, paint, expected_code) in [
        (
            "missing_id",
            RotationDeg::D0,
            vec![],
            StateCode::PlaceableNotFound,
        ),
        (
            "blk_brick",
            RotationDeg::D90,
            vec![],
            StateCode::RotationNotAllowed,
        ),
        (
            "blk_brick",
            RotationDeg::D0,
            vec![Paint {
                part: 1,
                color: Some("#112233".into()),
                pattern: None,
            }],
            StateCode::InvalidPaint,
        ),
    ] {
        let err = island
            .record_confirmed_placement(
                &cat,
                ConfirmedPlacement {
                    entity_id: "bad-p".into(),
                    placeable_id: placeable_id.into(),
                    at: IslandPoint::new(5, 0, 5),
                    rotation_deg,
                    paint,
                    evidence: confirmed_evidence(1, 10, Some(100)),
                },
            )
            .unwrap_err();
        assert_eq!(err.code, expected_code.as_str());
    }
    assert_eq!(
        island.invalidate_entity("absent").unwrap_err().code,
        StateCode::EntityNotFound.as_str()
    );
    assert_eq!(island, baseline);
}

#[test]
fn successful_landmark_removal_and_entity_invalidation_are_monotonic() {
    let cat = catalog();
    let mut island = IslandState::new("mutation-guards").unwrap();
    let first = island
        .calibrate_landmark(LandmarkAnchor {
            landmark_id: "anchor".into(),
            label: "Anchor".into(),
            position: IslandPoint::new(0, 0, 0),
            calibrated_at: 1,
        })
        .unwrap();
    let removed = island.remove_landmark("anchor").unwrap();
    assert_eq!(removed, first + 1);
    assert_recorded(
        island
            .record_confirmed_placement(
                &cat,
                ConfirmedPlacement {
                    entity_id: "bench".into(),
                    placeable_id: "furn_bench_2x1x1".into(),
                    at: IslandPoint::new(3, 0, 3),
                    rotation_deg: RotationDeg::D0,
                    paint: vec![],
                    evidence: confirmed_evidence(1, 10, Some(100)),
                },
            )
            .unwrap(),
    );
    let before = island.revision();
    island.invalidate_entity("bench").unwrap();
    assert_eq!(island.revision(), before + 1);
    assert_eq!(
        island.cell(IslandPoint::new(3, 0, 3)),
        CellState::Unknown { evidence: None }
    );
    assert_eq!(
        island.cell(IslandPoint::new(4, 0, 3)),
        CellState::Unknown { evidence: None }
    );
}

#[test]
fn inventory_snapshot_distinguishes_uninventoried_from_zero_stock() {
    let mut inv = InventorySnapshot::new(100, Some(200)).unwrap();
    assert_eq!(inv.stock("blk_brick"), ItemStock::Uninventoried);
    assert_eq!(inv.counted_quantity("blk_brick"), None);
    assert!(!inv.is_counted("blk_brick"));
    assert_eq!(
        inv.check_requirement("blk_brick", 0, 150),
        StockCheck::Uninventoried
    );

    // Explicitly record 0 stock for blk_brick and 25 for mat_wood.
    inv.set_counted("blk_brick", 0).unwrap();
    inv.set_counted("mat_wood", 25).unwrap();
    assert_eq!(inv.stock("blk_brick"), ItemStock::Counted { quantity: 0 });
    assert_eq!(inv.counted_quantity("blk_brick"), Some(0));
    assert!(inv.is_counted("blk_brick"));
    assert_eq!(inv.stock("mat_stone"), ItemStock::Uninventoried);

    assert_eq!(
        inv.check_requirement("blk_brick", 1, 150),
        StockCheck::Insufficient {
            available: 0,
            missing: 1
        }
    );
    assert_eq!(
        inv.check_requirement("blk_brick", 0, 150),
        StockCheck::Sufficient { available: 0 }
    );
    assert_eq!(
        inv.check_requirement("mat_wood", 25, 150),
        StockCheck::Sufficient { available: 25 }
    );
    assert_eq!(
        inv.check_requirement("mat_wood", 30, 150),
        StockCheck::Insufficient {
            available: 25,
            missing: 5
        }
    );
    // Out-of-window logical time -> Stale (both before captured_at and after valid_until).
    assert_eq!(inv.check_requirement("mat_wood", 1, 99), StockCheck::Stale);
    assert_eq!(inv.check_requirement("mat_wood", 1, 201), StockCheck::Stale);

    // JSON round-trip preserves zero vs uninventoried distinction.
    let encoded = inv.to_json_string().unwrap();
    let decoded = InventorySnapshot::from_json_str(&encoded).unwrap();
    assert_eq!(decoded, inv);
    assert_eq!(
        decoded.stock("blk_brick"),
        ItemStock::Counted { quantity: 0 }
    );
    assert_eq!(decoded.stock("mat_stone"), ItemStock::Uninventoried);

    // Mark back to uninventoried.
    assert!(inv.mark_uninventoried("blk_brick"));
    assert!(!inv.mark_uninventoried("blk_brick"));
    assert_eq!(inv.stock("blk_brick"), ItemStock::Uninventoried);

    // Validation failures.
    assert_eq!(
        InventorySnapshot::new(200, Some(100)).unwrap_err().code,
        StateCode::InvalidEvidence.as_str()
    );
    assert_eq!(
        inv.set_counted("   ", 1).unwrap_err().code,
        StateCode::InvalidItemId.as_str()
    );
    assert_eq!(
        inv.set_counted("sprite.png", 1).unwrap_err().code,
        StateCode::RedlineUrlMedia.as_str()
    );
    assert_eq!(
        InventorySnapshot::from_json_str(r#"{"captured_at":1,"counts":{"a":1,"a":2}}"#)
            .unwrap_err()
            .code,
        StateCode::InvalidJson.as_str()
    );
}

#[test]
fn content_digests_are_stable_and_formatting_independent() {
    let cat_a = catalog();
    let bp_ground_a = ground();
    let bp_benches_a = benches();

    // Re-serialize with compact formatting and CRLF; digests must match identically.
    let compact_cat = serde_json::to_string(&cat_a).unwrap();
    let crlf_ground = GROUND.replace('\n', "\r\n");
    let cat_b = Catalog::from_json_str(&compact_cat).unwrap();
    let bp_ground_b = Blueprint::from_json_str(&crlf_ground).unwrap();

    assert_eq!(cat_a.content_digest(), cat_b.content_digest());
    assert_eq!(bp_ground_a.content_digest(), bp_ground_b.content_digest());
    assert_ne!(bp_ground_a.content_digest(), bp_benches_a.content_digest());

    // Golden cross-process/cross-platform SHA-256 digests (independently verified with Python hashlib).
    assert_eq!(
        bp_ground_a.content_digest().to_string(),
        "sha256:fa49c91c9be7c7550cfc20267a4e72d0413577b7c19fd6227631630bebfc85fd"
    );
    assert_eq!(
        cat_a.content_digest().to_string(),
        "sha256:c523661aa89381189be7e8ed02e633b946d47d6aeae9d8f78cd1d78164d3e16f"
    );
}

#[test]
fn multi_cell_authorization_must_be_empty_blockers_and_paint_order() {
    let cat = catalog();
    let bp = benches();
    let anchor = IslandPoint::new(0, 0, 0);
    let mut island = IslandState::new("island-benches-auth").unwrap();

    // Mark the entire projected 6x1x6 blueprint bounds (bp 0..6 shifted by anchor (1,0,1) -> -1..5) empty.
    let mut empty_all = Vec::new();
    for z in -1..5i64 {
        for x in -1..5i64 {
            empty_all.push(vision_obs(
                IslandPoint::new(x, 0, z),
                VisionCellState::Empty,
                10,
                Some(200),
            ));
        }
    }
    island.apply_vision_batch(&empty_all).unwrap();

    // All 4 benches (8 cells) buildable, 6 must_be_empty cells satisfied -> 4 PlaceOperations.
    let cand = OperationCandidate::project(&bp, &cat, &island, anchor, 50).unwrap();
    assert_eq!(cand.summary().buildable, 8);
    assert_eq!(cand.summary().satisfied, 6);
    assert_eq!(cand.summary().needs_verification, 0);
    assert_eq!(cand.summary().conflict, 0);
    let ctx = ExecutionContext {
        blueprint: &bp,
        catalog: &cat,
        island: &island,
        placement_anchor: anchor,
        logical_time: 50,
    };
    let exec = cand
        .authorize(ExecutionTarget::OfflineSimulation, &ctx)
        .unwrap();
    assert_eq!(exec.operations().len(), 4);

    // Place bench-0 -> 3 remaining PlaceOperations.
    assert_recorded(
        island
            .record_confirmed_placement(
                &cat,
                ConfirmedPlacement {
                    entity_id: "bench-0-placed".into(),
                    placeable_id: "furn_bench_2x1x1".into(),
                    at: IslandPoint::new(0, 0, 0),
                    rotation_deg: RotationDeg::D0,
                    paint: vec![Paint {
                        part: 1,
                        color: Some("#266C68".into()),
                        pattern: None,
                    }],
                    evidence: confirmed_evidence(1, 20, Some(200)),
                },
            )
            .unwrap(),
    );
    let cand2 = OperationCandidate::project(&bp, &cat, &island, anchor, 50).unwrap();
    assert_eq!(cand2.summary().satisfied, 8);
    assert_eq!(cand2.summary().buildable, 6);
    let ctx2 = ExecutionContext {
        blueprint: &bp,
        catalog: &cat,
        island: &island,
        placement_anchor: anchor,
        logical_time: 50,
    };
    let exec2 = cand2
        .authorize(ExecutionTarget::OfflineSimulation, &ctx2)
        .unwrap();
    assert_eq!(exec2.operations().len(), 3);

    // OccupiedUnknown in must_be_empty zone blocks authorization (never skips or demolishes).
    let mut blocked = island.clone();
    blocked
        .apply_vision_observation(vision_obs(
            IslandPoint::new(4, 0, 0),
            VisionCellState::Occupied,
            30,
            Some(200),
        ))
        .unwrap();
    let blocked_cand = OperationCandidate::project(&bp, &cat, &blocked, anchor, 50).unwrap();
    assert_eq!(blocked_cand.summary().conflict, 1);
    assert_eq!(
        blocked_cand
            .authorize(
                ExecutionTarget::OfflineSimulation,
                &ExecutionContext {
                    blueprint: &bp,
                    catalog: &cat,
                    island: &blocked,
                    placement_anchor: anchor,
                    logical_time: 50,
                }
            )
            .unwrap_err()
            .code,
        StateCode::CandidateHasConflicts.as_str()
    );

    // Overlapping MustBeEmpty zones deduplicate cleanly and check overflow.
    let mut overlap_zones = bp.clone();
    let existing_empty = overlap_zones
        .zones
        .iter()
        .find(|z| z.kind == ZoneKind::MustBeEmpty)
        .unwrap()
        .clone();
    overlap_zones.zones.push(existing_empty);
    let dedup = OperationCandidate::project(&overlap_zones, &cat, &island, anchor, 50).unwrap();
    assert_eq!(dedup.cells().len(), 14);
    assert_eq!(
        OperationCandidate::project(
            &overlap_zones,
            &cat,
            &island,
            IslandPoint::new(i64::MAX, 0, 0),
            50
        )
        .unwrap_err()
        .code,
        StateCode::CoordinateOverflow.as_str()
    );

    // Structurally invalid blueprint cannot be projected.
    let mut invalid_bp = ground();
    invalid_bp.fills.push(invalid_bp.fills[0].clone());
    assert_eq!(
        OperationCandidate::project(&invalid_bp, &cat, &island, anchor, 50)
            .unwrap_err()
            .code,
        StateCode::InvalidBlueprint.as_str()
    );

    // Empty blueprint is ViewOnly and never executable.
    let mut empty_bp = ground();
    empty_bp.fills.clear();
    let empty_cand = OperationCandidate::project(&empty_bp, &cat, &island, anchor, 50).unwrap();
    assert_eq!(empty_cand.capability().level, CapabilityLevel::ViewOnly);
    assert_eq!(
        empty_cand
            .authorize(
                ExecutionTarget::OfflineSimulation,
                &ExecutionContext {
                    blueprint: &empty_bp,
                    catalog: &cat,
                    island: &island,
                    placement_anchor: anchor,
                    logical_time: 50,
                }
            )
            .unwrap_err()
            .code,
        StateCode::ViewOnlyNotExecutable.as_str()
    );

    // Multi-part paint order independence and pattern mismatch detection.
    let mut painted_bp = ground();
    painted_bp.bounds.size = dims(1, 1, 1);
    painted_bp.fills[0].bounds.size = dims(1, 1, 1);
    painted_bp.fills[0].placeable_id = "blk_paint_tile".into();
    painted_bp.fills[0].paint = vec![
        Paint {
            part: 2,
            color: Some("#AABBCC".into()),
            pattern: None,
        },
        Paint {
            part: 1,
            color: Some("#112233".into()),
            pattern: Some("stripe".into()),
        },
    ];
    let mut paint_island = IslandState::new("paint-order").unwrap();
    assert_recorded(
        paint_island
            .record_confirmed_placement(
                &cat,
                ConfirmedPlacement {
                    entity_id: "tile-0".into(),
                    placeable_id: "blk_paint_tile".into(),
                    at: IslandPoint::new(0, 0, 0),
                    rotation_deg: RotationDeg::D0,
                    paint: vec![
                        Paint {
                            part: 1,
                            color: Some("#112233".into()),
                            pattern: Some("stripe".into()),
                        },
                        Paint {
                            part: 2,
                            color: Some("#aabbcc".into()),
                            pattern: None,
                        },
                    ],
                    evidence: confirmed_evidence(1, 10, Some(100)),
                },
            )
            .unwrap(),
    );
    let matched =
        OperationCandidate::project(&painted_bp, &cat, &paint_island, anchor, 50).unwrap();
    assert_eq!(matched.summary().satisfied, 1);

    painted_bp.fills[0].paint[1].pattern = Some("checker".into());
    let mismatched_pat =
        OperationCandidate::project(&painted_bp, &cat, &paint_island, anchor, 50).unwrap();
    assert_eq!(mismatched_pat.summary().conflict, 1);
    assert_eq!(
        mismatched_pat.cells()[0].reason,
        ProjectionReasonCode::PaintMismatch
    );
}

struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u32) -> u32 {
        ((self.next_u64() >> 32) % u64::from(n)) as u32
    }
    fn range_i64(&mut self, lo: i64, hi_inclusive: i64) -> i64 {
        let span = (hi_inclusive - lo + 1) as u64;
        lo + (self.next_u64() % span) as i64
    }
}

#[test]
fn seeded_property_projection_invariants_and_unknown_default() {
    let cat = catalog();
    let sample_ground = ground();

    for seed in 0..200u64 {
        let mut r = Rng::new(seed);
        let base_x = r.below(6);
        let base_y = r.below(3);
        let base_z = r.below(6);

        let mut bp = sample_ground.clone();
        bp.fills.clear();
        bp.entities.clear();
        bp.zones.clear();
        bp.bounds = GridBox {
            min: pt(base_x, base_y, base_z),
            size: dims(12, 3, 12),
        };
        bp.anchor = if r.below(2) == 0 {
            None
        } else {
            Some(pt(
                base_x + r.below(12),
                base_y + r.below(3),
                base_z + r.below(12),
            ))
        };

        // Allocate non-overlapping slots on a 2D partition of the 12x12 grid so the blueprint is valid.
        let mut occupied_bp = BTreeSet::<(u32, u32, u32)>::new();
        let mut expected_targets_bp = BTreeSet::<(u32, u32, u32)>::new();

        // Add 1..=3 fills
        for _ in 0..(1 + r.below(3)) {
            let fx = base_x + r.below(10);
            let fy = base_y + r.below(2);
            let fz = base_z + r.below(10);
            let fw = 1 + r.below(3);
            let fd = 1 + r.below(3);
            let mut cells = Vec::new();
            let mut clash = false;
            for dz in 0..fd {
                for dx in 0..fw {
                    let c = (fx + dx, fy, fz + dz);
                    if occupied_bp.contains(&c) {
                        clash = true;
                    }
                    cells.push(c);
                }
            }
            if !clash {
                for &c in &cells {
                    occupied_bp.insert(c);
                    expected_targets_bp.insert(c);
                }
                bp.fills.push(Fill {
                    placeable_id: "blk_brick".into(),
                    bounds: GridBox {
                        min: pt(fx, fy, fz),
                        size: dims(fw, 1, fd),
                    },
                    rotation_deg: RotationDeg::D0,
                    paint: vec![],
                });
            }
        }

        // Add 0..=3 rotated multi-cell benches
        for idx in 0..r.below(4) {
            let ex = base_x + r.below(10);
            let ey = base_y + r.below(2);
            let ez = base_z + r.below(10);
            let rot = RotationDeg::try_from(r.below(4) as u16 * 90).unwrap();
            let (ew, _ed) = match rot {
                RotationDeg::D0 | RotationDeg::D180 => (2, 1),
                RotationDeg::D90 | RotationDeg::D270 => (1, 2),
            };
            let cells = if ew == 2 {
                vec![(ex, ey, ez), (ex + 1, ey, ez)]
            } else {
                vec![(ex, ey, ez), (ex, ey, ez + 1)]
            };
            if cells.iter().all(|c| !occupied_bp.contains(c)) {
                for &c in &cells {
                    occupied_bp.insert(c);
                    expected_targets_bp.insert(c);
                }
                bp.entities.push(Entity {
                    uid: format!("b{idx}"),
                    placeable_id: "furn_bench_2x1x1".into(),
                    at: pt(ex, ey, ez),
                    rotation_deg: rot,
                    paint: vec![],
                    attach: None,
                    fine_offset: None,
                    support_entity_uid: None,
                });
            }
        }

        // Add 0..=2 MustBeEmpty zones (may overlap each other, never occupied_bp).
        let mut must_be_empty_bp = BTreeSet::<(u32, u32, u32)>::new();
        for _ in 0..r.below(3) {
            let zx = base_x + r.below(10);
            let zy = base_y + r.below(2);
            let zz = base_z + r.below(10);
            let zw = 1 + r.below(3);
            let zd = 1 + r.below(3);
            let mut zcells = Vec::new();
            for dz in 0..zd {
                for dx in 0..zw {
                    zcells.push((zx + dx, zy, zz + dz));
                }
            }
            if zcells.iter().all(|c| !occupied_bp.contains(c)) {
                for &c in &zcells {
                    must_be_empty_bp.insert(c);
                    expected_targets_bp.insert(c);
                }
                bp.zones.push(Zone {
                    kind: ZoneKind::MustBeEmpty,
                    bounds: GridBox {
                        min: pt(zx, zy, zz),
                        size: dims(zw, 1, zd),
                    },
                });
            }
        }

        bp.validate(&cat)
            .unwrap_or_else(|e| panic!("seed {seed}: generated invalid blueprint {e:?}"));

        let anchor = IslandPoint::new(
            r.range_i64(-50, 50),
            r.range_i64(-10, 10),
            r.range_i64(-50, 50),
        );
        let expected_island_targets: BTreeSet<IslandPoint> = expected_targets_bp
            .iter()
            .map(|&(x, y, z)| {
                IslandPoint::project_blueprint_point(anchor, &pt(x, y, z), bp.effective_anchor())
                    .unwrap()
            })
            .collect();

        let mut island = IslandState::new(format!("prop-{seed}")).unwrap();
        let mut written_points = BTreeSet::<IslandPoint>::new();
        let mut action_seq = 1u64;

        // Randomly populate a subset of target cells with vision / confirmed placements.
        for &target in &expected_island_targets {
            match r.below(6) {
                0 => {
                    // Leave unrecorded
                }
                1 => {
                    let t = u64::from(r.below(100));
                    let exp = Some(t + u64::from(r.below(80)));
                    island
                        .apply_vision_observation(vision_obs(
                            target,
                            VisionCellState::Empty,
                            t,
                            exp,
                        ))
                        .unwrap();
                    written_points.insert(target);
                }
                2 => {
                    let t = u64::from(r.below(100));
                    island
                        .apply_vision_observation(vision_obs(
                            target,
                            VisionCellState::Occupied,
                            t,
                            Some(t + 50),
                        ))
                        .unwrap();
                    written_points.insert(target);
                }
                3 => {
                    let t = u64::from(r.below(100));
                    island
                        .apply_vision_observation(vision_obs(
                            target,
                            VisionCellState::Unknown,
                            t,
                            Some(t + 50),
                        ))
                        .unwrap();
                    written_points.insert(target);
                }
                4 => {
                    // Try recording a 1x1x1 brick
                    let t = u64::from(r.below(100));
                    let exp = Some(t + u64::from(r.below(80)));
                    let id = format!("p-{action_seq}");
                    if matches!(
                        island.record_confirmed_placement(
                            &cat,
                            ConfirmedPlacement {
                                entity_id: id,
                                placeable_id: "blk_brick".into(),
                                at: target,
                                rotation_deg: RotationDeg::D0,
                                paint: vec![],
                                evidence: confirmed_evidence(action_seq, t, exp),
                            },
                        ),
                        Ok(PlacementOutcome::Recorded { .. })
                    ) {
                        action_seq += 1;
                        written_points.insert(target);
                    }
                }
                _ => {
                    // Try recording a 2x1x1 rotated bench
                    let t = u64::from(r.below(100));
                    let exp = Some(t + u64::from(r.below(80)));
                    let rot = RotationDeg::try_from(r.below(4) as u16 * 90).unwrap();
                    let id = format!("m-{action_seq}");
                    if matches!(
                        island.record_confirmed_placement(
                            &cat,
                            ConfirmedPlacement {
                                entity_id: id.clone(),
                                placeable_id: "furn_bench_2x1x1".into(),
                                at: target,
                                rotation_deg: rot,
                                paint: vec![],
                                evidence: confirmed_evidence(action_seq, t, exp),
                            },
                        ),
                        Ok(PlacementOutcome::Recorded { .. })
                    ) {
                        action_seq += 1;
                        for &c in &island.entity(&id).unwrap().cells {
                            written_points.insert(c);
                        }
                    }
                }
            }
        }

        // Property 1: Projection does NOT modify IslandState.
        let before_projection = island.clone();
        let logical_time = u64::from(r.below(200));
        let candidate =
            OperationCandidate::project(&bp, &cat, &island, anchor, logical_time).unwrap();
        assert_eq!(
            island, before_projection,
            "seed {seed}: projection mutated island"
        );

        // Property 2: Every target cell appears once and belongs to exactly one of the 4 classes.
        let mut seen = BTreeSet::new();
        for cell in candidate.cells() {
            assert!(
                seen.insert(cell.at),
                "seed {seed}: duplicate projected cell {:?}",
                cell.at
            );
            assert!(
                !cell.reason_code().is_empty(),
                "seed {seed}: empty reason code"
            );
        }
        assert_eq!(
            seen, expected_island_targets,
            "seed {seed}: projected cell set mismatch"
        );
        let s = candidate.summary();
        assert_eq!(
            s.total(),
            expected_island_targets.len(),
            "seed {seed}: summary total mismatch"
        );
        assert_eq!(s.satisfied, candidate.satisfied_cells().count());
        assert_eq!(s.buildable, candidate.buildable_cells().count());
        assert_eq!(
            s.needs_verification,
            candidate.needs_verification_cells().count()
        );
        assert_eq!(s.conflict, candidate.conflict_cells().count());

        // Independent reference checks for every non-known target cell in the
        // random multi-fill/entity/zone projection, including reason codes.
        for projected in candidate.cells() {
            if let Some(expected) = reference_nonknown_projection(
                &island.cell(projected.at),
                &projected.source,
                logical_time,
            ) {
                assert_eq!(
                    (projected.classification, projected.reason),
                    expected,
                    "seed {seed}: reference mismatch at {:?}",
                    projected.at
                );
            }
        }
        let expected_valid_until = candidate
            .cells()
            .iter()
            .filter_map(|cell| {
                if !matches!(
                    cell.classification,
                    CellClassification::Buildable | CellClassification::Satisfied
                ) {
                    return None;
                }
                match island.cell(cell.at) {
                    CellState::Empty { evidence } => evidence.valid_until,
                    CellState::OccupiedKnown(entity) => entity.evidence.valid_until(),
                    _ => None,
                }
            })
            .min();
        assert_eq!(candidate.binding().valid_until, expected_valid_until);
        assert!(
            candidate
                .binding()
                .valid_until
                .is_none_or(|until| until >= candidate.logical_time())
        );

        // Property 3: Unrecorded cells are ALWAYS Unknown { evidence: None }.
        for _ in 0..20 {
            let probe = IslandPoint::new(
                r.range_i64(-100, 100),
                r.range_i64(-20, 20),
                r.range_i64(-100, 100),
            );
            if !written_points.contains(&probe) {
                assert_eq!(
                    island.cell(probe),
                    CellState::Unknown { evidence: None },
                    "seed {seed}: unrecorded cell {probe:?} was not Unknown"
                );
            }
        }

        // Property 4: Vision Occupied / Unknown scan never erases or refreshes any OccupiedKnown entity.
        let known_before: Vec<_> = island.entities().values().cloned().collect();
        let mut blind_scan: Vec<_> = known_before
            .iter()
            .flat_map(|e| e.cells.iter().copied())
            .map(|p| {
                let st = if r.below(2) == 0 {
                    VisionCellState::Occupied
                } else {
                    VisionCellState::Unknown
                };
                vision_obs(p, st, 500, Some(999))
            })
            .collect();
        // Include an unrelated far-away Empty cell so the batch always executes a real state transition.
        blind_scan.push(vision_obs(
            IslandPoint::new(10_000, 0, 10_000),
            VisionCellState::Empty,
            500,
            Some(999),
        ));
        island.apply_vision_batch(&blind_scan).unwrap();
        let known_after: Vec<_> = island.entities().values().cloned().collect();
        assert_eq!(
            known_after, known_before,
            "seed {seed}: blind vision scan altered OccupiedKnown entities"
        );
        for entity in &known_before {
            for &cell_pt in &entity.cells {
                assert_eq!(
                    island.cell(cell_pt),
                    CellState::OccupiedKnown(entity.clone()),
                    "seed {seed}: blind vision scan altered OccupiedKnown cell {cell_pt:?}"
                );
            }
        }
    }
}

fn reference_simple_classification(cell: &CellState, logical_time: u64) -> CellClassification {
    match cell {
        CellState::Unknown { .. } => CellClassification::NeedsVerification,
        CellState::Empty { evidence } if evidence.is_fresh_at(logical_time) => {
            CellClassification::Buildable
        }
        CellState::Empty { .. } => CellClassification::NeedsVerification,
        CellState::OccupiedUnknown { .. } => CellClassification::Conflict,
        CellState::OccupiedKnown(_) => CellClassification::Satisfied,
    }
}

fn reference_nonknown_projection(
    cell: &CellState,
    source: &TargetSource,
    logical_time: u64,
) -> Option<(CellClassification, ProjectionReasonCode)> {
    if matches!(source, TargetSource::Entity { .. }) {
        return None;
    }
    let is_empty_zone = matches!(source, TargetSource::MustBeEmptyZone { .. });
    match cell {
        CellState::Unknown { .. } => Some((
            CellClassification::NeedsVerification,
            ProjectionReasonCode::CellUnknown,
        )),
        CellState::Empty { evidence } if evidence.is_fresh_at(logical_time) => Some((
            if is_empty_zone {
                CellClassification::Satisfied
            } else {
                CellClassification::Buildable
            },
            if is_empty_zone {
                ProjectionReasonCode::MustBeEmptySatisfied
            } else {
                ProjectionReasonCode::CellEmptyReady
            },
        )),
        CellState::Empty { .. } => Some((
            CellClassification::NeedsVerification,
            ProjectionReasonCode::EvidenceExpired,
        )),
        CellState::OccupiedUnknown { .. } => Some((
            CellClassification::Conflict,
            if is_empty_zone {
                ProjectionReasonCode::MustBeEmptyOccupiedUnknown
            } else {
                ProjectionReasonCode::CellOccupiedUnknown
            },
        )),
        CellState::OccupiedKnown(_) => None,
    }
}

#[test]
fn independent_reference_model_covers_all_four_projection_classes() {
    let cat = catalog();
    let anchor = IslandPoint::new(0, 0, 0);
    for seed in 0..200u64 {
        let mut bp = ground();
        bp.bounds = GridBox {
            min: pt(0, 0, 0),
            size: dims(1, 1, 1),
        };
        bp.fills[0].bounds = bp.bounds.clone();
        bp.fills.truncate(1);
        bp.entities.clear();
        bp.zones.clear();
        let mut island = IslandState::new(format!("ref-{seed}")).unwrap();
        let state = seed % 6;
        let expected = match state {
            0 => CellState::Unknown { evidence: None },
            1 => {
                let obs = vision_obs(anchor, VisionCellState::Empty, 10, Some(100));
                let evidence = obs.evidence.clone();
                island.apply_vision_observation(obs).unwrap();
                CellState::Empty { evidence }
            }
            2 => {
                let obs = vision_obs(anchor, VisionCellState::Empty, 10, Some(20));
                let evidence = obs.evidence.clone();
                island.apply_vision_observation(obs).unwrap();
                CellState::Empty { evidence }
            }
            3 => {
                let obs = vision_obs(anchor, VisionCellState::Occupied, 10, Some(100));
                let evidence = obs.evidence.clone();
                island.apply_vision_observation(obs).unwrap();
                CellState::OccupiedUnknown { evidence }
            }
            4 => {
                let obs = vision_obs(anchor, VisionCellState::Unknown, 10, Some(100));
                let evidence = obs.evidence.clone();
                island.apply_vision_observation(obs).unwrap();
                CellState::Unknown {
                    evidence: Some(evidence),
                }
            }
            _ => {
                assert_recorded(
                    island
                        .record_confirmed_placement(
                            &cat,
                            ConfirmedPlacement {
                                entity_id: "ref-known".into(),
                                placeable_id: "blk_brick".into(),
                                at: anchor,
                                rotation_deg: RotationDeg::D0,
                                paint: vec![],
                                evidence: confirmed_evidence(1, 10, Some(100)),
                            },
                        )
                        .unwrap(),
                );
                island.cell(anchor)
            }
        };
        let logical_time = 50;
        let candidate =
            OperationCandidate::project(&bp, &cat, &island, anchor, logical_time).unwrap();
        assert_eq!(candidate.cells().len(), 1);
        assert_eq!(
            candidate.cells()[0].classification,
            reference_simple_classification(&expected, logical_time),
            "seed {seed} reference classification mismatch"
        );
        assert_eq!(candidate.checked_cell_count(), 1);
        if state == 2 {
            let ctx = ExecutionContext {
                blueprint: &bp,
                catalog: &cat,
                island: &island,
                placement_anchor: anchor,
                logical_time,
            };
            assert_eq!(
                candidate
                    .authorize(ExecutionTarget::OfflineSimulation, &ctx)
                    .unwrap_err()
                    .code,
                StateCode::CandidateNeedsVerification.as_str()
            );
        }
    }
    let vision = vision_obs(anchor, VisionCellState::Empty, 50, Some(100));
    assert!(!vision.evidence.is_fresh_at(49));
    assert!(vision.evidence.is_fresh_at(50));
    let confirmed = confirmed_evidence(99, 50, Some(100));
    assert!(!confirmed.is_fresh_at(49));
    assert!(confirmed.is_fresh_at(50));
}

#[test]
fn p1_counterexample_skipped_newer_vision_blocks_older_empty() {
    let hw_cat = hardware_catalog();
    let bp = ground();
    let anchor = IslandPoint::new(0, 0, 0);
    let cells: Vec<IslandPoint> = bp.fills[0]
        .cells()
        .unwrap()
        .map(|p| IslandPoint::project_blueprint_point(anchor, &p, bp.effective_anchor()).unwrap())
        .collect();
    let cell0 = cells[0];

    for skipped_state in [VisionCellState::Occupied, VisionCellState::Unknown] {
        let mut island = IslandState::new("p1-skipped-watermark").unwrap();
        let init_empty: Vec<_> = cells
            .iter()
            .map(|&pt| vision_obs(pt, VisionCellState::Empty, 10, Some(200)))
            .collect();
        island.apply_vision_batch(&init_empty).unwrap();
        assert_recorded(
            island
                .record_confirmed_placement(
                    &hw_cat,
                    ConfirmedPlacement {
                        entity_id: "brick-0".into(),
                        placeable_id: "blk_brick".into(),
                        at: cell0,
                        rotation_deg: RotationDeg::D0,
                        paint: vec![],
                        evidence: confirmed_evidence(1, 20, Some(150)),
                    },
                )
                .unwrap(),
        );

        // Newer Occupied/Unknown at t=30 must advance watermark without extending placement valid_until.
        let digest_before = island.content_digest();
        let rev_before = island.revision();
        island
            .apply_vision_observation(vision_obs(cell0, skipped_state, 30, Some(300)))
            .unwrap();
        assert_ne!(island.content_digest(), digest_before);
        assert_eq!(island.revision(), rev_before + 1);
        match island.cell(cell0) {
            CellState::OccupiedKnown(entity) => {
                assert_eq!(entity.evidence.confirmed_at(), 20);
                assert_eq!(entity.evidence.valid_until(), Some(150));
            }
            other => panic!("expected OccupiedKnown after {skipped_state:?}, got {other:?}"),
        }

        // Older Empty at t=25 and equal-time Empty at t=30 must NOT revoke cell0.
        for stale_t in [25u64, 30u64] {
            let rev = island.revision();
            island
                .apply_vision_observation(vision_obs(
                    cell0,
                    VisionCellState::Empty,
                    stale_t,
                    Some(200),
                ))
                .unwrap();
            assert_eq!(island.revision(), rev);
            assert!(island.entity("brick-0").is_some());
        }

        let cand = OperationCandidate::project(&bp, &hw_cat, &island, anchor, 50).unwrap();
        assert_eq!(cand.summary().satisfied, 1);
        assert_eq!(cand.summary().buildable, 99);
        let ctx = ExecutionContext {
            blueprint: &bp,
            catalog: &hw_cat,
            island: &island,
            placement_anchor: anchor,
            logical_time: 50,
        };
        let exec = cand.authorize(ExecutionTarget::Hardware, &ctx).unwrap();
        assert_eq!(exec.operations().len(), 99);
        assert!(exec.operations().iter().all(|op| op.at != cell0));

        // Strictly newer Empty at t=31 DOES revoke cell0.
        island
            .apply_vision_observation(vision_obs(cell0, VisionCellState::Empty, 31, Some(200)))
            .unwrap();
        assert!(island.entity("brick-0").is_none());
        assert!(matches!(island.cell(cell0), CellState::Empty { .. }));
    }
}

#[test]
fn p1_counterexample_invalidated_entity_rejects_older_empty() {
    let hw_cat = hardware_catalog();
    let bp = ground();
    let anchor = IslandPoint::new(0, 0, 0);
    let cells: Vec<IslandPoint> = bp.fills[0]
        .cells()
        .unwrap()
        .map(|p| IslandPoint::project_blueprint_point(anchor, &p, bp.effective_anchor()).unwrap())
        .collect();
    let cell0 = cells[0];

    let mut island = IslandState::new("p1-invalidated-watermark").unwrap();
    let init_empty: Vec<_> = cells
        .iter()
        .map(|&pt| vision_obs(pt, VisionCellState::Empty, 10, Some(200)))
        .collect();
    island.apply_vision_batch(&init_empty).unwrap();
    assert_recorded(
        island
            .record_confirmed_placement(
                &hw_cat,
                ConfirmedPlacement {
                    entity_id: "brick-0".into(),
                    placeable_id: "blk_brick".into(),
                    at: cell0,
                    rotation_deg: RotationDeg::D0,
                    paint: vec![],
                    evidence: confirmed_evidence(1, 20, Some(150)),
                },
            )
            .unwrap(),
    );

    island.invalidate_entity("brick-0").unwrap();
    assert_eq!(island.cell(cell0), CellState::Unknown { evidence: None });

    // Older Empty (t=15) and equal-time Empty (t=20) must NOT turn invalidated cell into Empty.
    for stale_t in [15u64, 20u64] {
        island
            .apply_vision_observation(vision_obs(
                cell0,
                VisionCellState::Empty,
                stale_t,
                Some(200),
            ))
            .unwrap();
        assert_eq!(island.cell(cell0), CellState::Unknown { evidence: None });
    }

    let cand = OperationCandidate::project(&bp, &hw_cat, &island, anchor, 50).unwrap();
    assert_eq!(cand.summary().needs_verification, 1);
    let ctx = ExecutionContext {
        blueprint: &bp,
        catalog: &hw_cat,
        island: &island,
        placement_anchor: anchor,
        logical_time: 50,
    };
    assert_eq!(
        cand.authorize(ExecutionTarget::Hardware, &ctx)
            .unwrap_err()
            .code,
        StateCode::CandidateNeedsVerification.as_str()
    );

    // Strictly newer Empty (t=21) is accepted.
    island
        .apply_vision_observation(vision_obs(cell0, VisionCellState::Empty, 21, Some(200)))
        .unwrap();
    assert!(matches!(island.cell(cell0), CellState::Empty { .. }));
}

#[test]
fn p1_counterexample_multi_cell_invalidation_preserves_sibling_watermark() {
    let cat = catalog();
    let a = IslandPoint::new(0, 0, 0);
    let b = IslandPoint::new(1, 0, 0);
    let mut island = IslandState::new("p1-multi-sibling").unwrap();
    assert_recorded(
        island
            .record_confirmed_placement(
                &cat,
                ConfirmedPlacement {
                    entity_id: "bench-0".into(),
                    placeable_id: "furn_bench_2x1x1".into(),
                    at: a,
                    rotation_deg: RotationDeg::D0,
                    paint: vec![],
                    evidence: confirmed_evidence(1, 20, Some(150)),
                },
            )
            .unwrap(),
    );

    // Batch 1: t=25 Empty on A invalidates the whole multi-cell entity.
    island
        .apply_vision_observation(vision_obs(a, VisionCellState::Empty, 25, Some(200)))
        .unwrap();
    assert!(island.entity("bench-0").is_none());
    assert!(matches!(island.cell(a), CellState::Empty { .. }));
    assert_eq!(island.cell(b), CellState::Unknown { evidence: None });

    // Batch 2: stale t=15 and equal t=20 Empty on sibling B must NOT turn B into Empty.
    for stale_t in [15u64, 20u64] {
        island
            .apply_vision_observation(vision_obs(b, VisionCellState::Empty, stale_t, Some(200)))
            .unwrap();
        assert_eq!(island.cell(b), CellState::Unknown { evidence: None });
    }

    // Batch 3: strictly newer t=21 Empty on sibling B is accepted.
    island
        .apply_vision_observation(vision_obs(b, VisionCellState::Empty, 21, Some(200)))
        .unwrap();
    assert!(matches!(island.cell(b), CellState::Empty { .. }));
}

#[test]
fn p3_counterexample_stale_confirmed_placement_downgraded_after_newer_empty() {
    let cat = catalog();
    let p = IslandPoint::new(0, 0, 0);
    let mut island = IslandState::new("p3-stale-confirm").unwrap();
    island
        .apply_vision_observation(vision_obs(p, VisionCellState::Empty, 25, Some(200)))
        .unwrap();
    let snapshot = island.clone();

    let outcome = island
        .record_confirmed_placement(
            &cat,
            ConfirmedPlacement {
                entity_id: "stale-brick".into(),
                placeable_id: "blk_brick".into(),
                at: p,
                rotation_deg: RotationDeg::D0,
                paint: vec![],
                evidence: confirmed_evidence(1, 20, Some(150)),
            },
        )
        .unwrap();
    assert_eq!(
        outcome,
        PlacementOutcome::StaleDowngraded {
            revision: snapshot.revision()
        }
    );
    assert!(island.entity("stale-brick").is_none());
    assert_eq!(island, snapshot);
    assert!(matches!(island.cell(p), CellState::Empty { .. }));
}

#[test]
fn seeded_cross_batch_out_of_order_never_more_permissive_than_chronological() {
    let cat = catalog();
    let a = IslandPoint::new(0, 0, 0);
    let b = IslandPoint::new(1, 0, 0);
    let c = IslandPoint::new(5, 0, 0);

    #[derive(Clone, Debug)]
    enum Step {
        Vision {
            at: IslandPoint,
            state: VisionCellState,
            ts: u64,
        },
        PlaceSingle {
            id: String,
            at: IslandPoint,
            ts: u64,
        },
        PlaceBench {
            id: String,
            at: IslandPoint,
            ts: u64,
        },
        Invalidate {
            id: String,
            ts: u64,
        },
    }

    impl Step {
        fn ts(&self) -> u64 {
            match self {
                Self::Vision { ts, .. }
                | Self::PlaceSingle { ts, .. }
                | Self::PlaceBench { ts, .. }
                | Self::Invalidate { ts, .. } => *ts,
            }
        }
        fn kind_order(&self) -> u8 {
            match self {
                Self::PlaceSingle { .. } | Self::PlaceBench { .. } => 0,
                Self::Vision {
                    state: VisionCellState::Empty,
                    ..
                } => 1,
                Self::Vision {
                    state: VisionCellState::Unknown,
                    ..
                } => 2,
                Self::Vision {
                    state: VisionCellState::Occupied,
                    ..
                } => 3,
                Self::Invalidate { .. } => 4,
            }
        }
    }

    let apply_step = |island: &mut IslandState, step: &Step, seq: &mut u64| {
        *seq += 1;
        match step {
            Step::Vision { at, state, ts } => {
                island
                    .apply_vision_observation(vision_obs(*at, *state, *ts, Some(ts + 500)))
                    .unwrap();
            }
            Step::PlaceSingle { id, at, ts } => {
                let _ = island.record_confirmed_placement(
                    &cat,
                    ConfirmedPlacement {
                        entity_id: id.clone(),
                        placeable_id: "blk_brick".into(),
                        at: *at,
                        rotation_deg: RotationDeg::D0,
                        paint: vec![],
                        evidence: confirmed_evidence(*seq, *ts, Some(ts + 500)),
                    },
                );
            }
            Step::PlaceBench { id, at, ts } => {
                let _ = island.record_confirmed_placement(
                    &cat,
                    ConfirmedPlacement {
                        entity_id: id.clone(),
                        placeable_id: "furn_bench_2x1x1".into(),
                        at: *at,
                        rotation_deg: RotationDeg::D0,
                        paint: vec![],
                        evidence: confirmed_evidence(*seq, *ts, Some(ts + 500)),
                    },
                );
            }
            Step::Invalidate { id, .. } => {
                let _ = island.invalidate_entity(id);
            }
        }
    };

    // Part A: Pure-vision cross-batch out-of-order delivery is strictly order-independent
    // on cell state class and observed_at (including equal-timestamp conservative ties).
    for seed in 0..500u64 {
        let mut r = Rng::new(seed + 0xCAFE);
        let mut visions = Vec::new();
        for _ in 0..(4 + r.below(10)) {
            let ts = 10 + u64::from(r.below(8)) * 5;
            let state = match r.below(3) {
                0 => VisionCellState::Empty,
                1 => VisionCellState::Unknown,
                _ => VisionCellState::Occupied,
            };
            visions.push(Step::Vision {
                at: [a, b, c][r.below(3) as usize],
                state,
                ts,
            });
        }
        let mut chrono = visions.clone();
        chrono.sort_by_key(|s| (s.ts(), s.kind_order()));
        let mut shuffled = visions;
        for i in (1..shuffled.len()).rev() {
            let j = r.below((i + 1) as u32) as usize;
            shuffled.swap(i, j);
        }
        let mut chron_island = IslandState::new(format!("pv-chron-{seed}")).unwrap();
        let mut ooo_island = IslandState::new(format!("pv-ooo-{seed}")).unwrap();
        let (mut s1, mut s2) = (0, 0);
        for step in &chrono {
            apply_step(&mut chron_island, step, &mut s1);
        }
        for step in &shuffled {
            apply_step(&mut ooo_island, step, &mut s2);
        }
        for pt in [a, b, c] {
            assert_eq!(
                ooo_island.cell(pt),
                chron_island.cell(pt),
                "seed {seed}: pure-vision cross-batch mismatch at {pt:?}"
            );
            assert_eq!(
                ooo_island.latest_evidence_at(pt),
                chron_island.latest_evidence_at(pt),
                "seed {seed}: pure-vision watermark mismatch at {pt:?}"
            );
        }
    }

    // Part B: Single-cell full arbitrary cross-batch permutation (including future vision
    // observations arriving before stale PlaceSingle -> Ok(PlacementOutcome::StaleDowngraded)):
    // ooo must NEVER become Empty when chronological delivery is non-Empty.
    for seed in 0..500u64 {
        let mut r = Rng::new(seed + 0xF00D);
        let mut events = Vec::new();
        let place_ts = 20 + u64::from(r.below(8)) * 5;
        events.push(Step::PlaceSingle {
            id: "s1".into(),
            at: a,
            ts: place_ts,
        });
        if r.below(2) == 0 {
            events.push(Step::Invalidate {
                id: "s1".into(),
                ts: place_ts + 1,
            });
        }
        for _ in 0..(4 + r.below(10)) {
            let ts = 10 + u64::from(r.below(14)) * 5;
            let state = match r.below(5) {
                0..=1 => VisionCellState::Empty,
                2..=3 => VisionCellState::Unknown,
                _ => VisionCellState::Occupied,
            };
            events.push(Step::Vision { at: a, state, ts });
        }

        let mut chrono = events.clone();
        chrono.sort_by_key(|s| (s.ts(), s.kind_order()));
        let mut chron_island = IslandState::new(format!("sc-chron-{seed}")).unwrap();
        let mut seq = 0u64;
        for step in &chrono {
            apply_step(&mut chron_island, step, &mut seq);
        }

        let non_vision: Vec<Step> = chrono
            .iter()
            .filter(|s| !matches!(s, Step::Vision { .. }))
            .cloned()
            .collect();
        let mut visions: Vec<Step> = chrono
            .iter()
            .filter(|s| matches!(s, Step::Vision { .. }))
            .cloned()
            .collect();
        for i in (1..visions.len()).rev() {
            let j = r.below((i + 1) as u32) as usize;
            visions.swap(i, j);
        }
        let mut shuffled = Vec::with_capacity(non_vision.len() + visions.len());
        let (mut nv_idx, mut v_idx) = (0usize, 0usize);
        while nv_idx < non_vision.len() || v_idx < visions.len() {
            let take_nv = if nv_idx == non_vision.len() {
                false
            } else if v_idx == visions.len() {
                true
            } else {
                r.below(2) == 0
            };
            if take_nv {
                shuffled.push(non_vision[nv_idx].clone());
                nv_idx += 1;
            } else {
                shuffled.push(visions[v_idx].clone());
                v_idx += 1;
            }
        }

        let mut ooo_island = IslandState::new(format!("sc-ooo-{seed}")).unwrap();
        let mut ooo_seq = 0u64;
        for step in &shuffled {
            apply_step(&mut ooo_island, step, &mut ooo_seq);
        }

        let chron_cell = chron_island.cell(a);
        let ooo_cell = ooo_island.cell(a);
        if !matches!(chron_cell, CellState::Empty { .. }) {
            assert!(
                !matches!(ooo_cell, CellState::Empty { .. }),
                "seed {seed}: single-cell out-of-order became Empty (chron={chron_cell:?}, ooo={ooo_cell:?})\nchrono={chrono:?}\nshuffled={shuffled:?}"
            );
        }
    }

    // Part C: Multi-cell + single-cell causal placement/invalidation timeline with arbitrary
    // delayed and reordered cross-batch vision delivery (vision frames from ts <= t may be
    // arbitrarily delayed past any later placement, invalidation, or newer vision frame;
    // future vision frames never precede a real-time placement that hasn't occurred yet).
    for seed in 0..1_000u64 {
        let mut r = Rng::new(seed + 0xBEEF);
        let mut events = Vec::new();
        let mut next_id = 0u32;
        let mut active_ab = false;
        let mut active_c = false;
        let mut place_clock = 15u64;

        for _ in 0..(1 + r.below(4)) {
            place_clock += 10 + u64::from(r.below(3)) * 5;
            match r.below(3) {
                0 if !active_c => {
                    next_id += 1;
                    let id = format!("s{next_id}");
                    events.push(Step::PlaceSingle {
                        id: id.clone(),
                        at: c,
                        ts: place_clock,
                    });
                    if r.below(2) == 0 {
                        events.push(Step::Invalidate {
                            id,
                            ts: place_clock + 1,
                        });
                    } else {
                        active_c = true;
                    }
                }
                1 if !active_ab => {
                    next_id += 1;
                    let id = format!("s{next_id}");
                    events.push(Step::PlaceSingle {
                        id: id.clone(),
                        at: a,
                        ts: place_clock,
                    });
                    if r.below(2) == 0 {
                        events.push(Step::Invalidate {
                            id,
                            ts: place_clock + 1,
                        });
                    } else {
                        active_ab = true;
                    }
                }
                _ if !active_ab => {
                    next_id += 1;
                    let id = format!("m{next_id}");
                    events.push(Step::PlaceBench {
                        id: id.clone(),
                        at: a,
                        ts: place_clock,
                    });
                    if r.below(2) == 0 {
                        events.push(Step::Invalidate {
                            id,
                            ts: place_clock + 1,
                        });
                    } else {
                        active_ab = true;
                    }
                }
                _ => {}
            }
        }

        // Generate arbitrary vision observations across timestamps before, equal to, and after placements.
        for _ in 0..(4 + r.below(10)) {
            let ts = 10 + u64::from(r.below(16)) * 5;
            let state = match r.below(5) {
                0..=1 => VisionCellState::Empty,
                2..=3 => VisionCellState::Unknown,
                _ => VisionCellState::Occupied,
            };
            events.push(Step::Vision {
                at: [a, b, c][r.below(3) as usize],
                state,
                ts,
            });
        }

        // Chronological execution.
        let mut chrono = events.clone();
        chrono.sort_by_key(|s| (s.ts(), s.kind_order()));
        let mut chron_island = IslandState::new(format!("chron-{seed}")).unwrap();
        let mut seq = 0u64;
        for step in &chrono {
            apply_step(&mut chron_island, step, &mut seq);
        }

        // Cross-batch unrestricted vision delivery: vision observations at any timestamp
        // (including strictly newer frames ts > place_ts arriving before a placement) may
        // arrive in any order before, between, or after placements and invalidations.
        let non_vision: Vec<Step> = chrono
            .iter()
            .filter(|s| !matches!(s, Step::Vision { .. }))
            .cloned()
            .collect();
        let mut visions: Vec<Step> = chrono
            .iter()
            .filter(|s| matches!(s, Step::Vision { .. }))
            .cloned()
            .collect();
        for i in (1..visions.len()).rev() {
            let j = r.below((i + 1) as u32) as usize;
            visions.swap(i, j);
        }
        let mut delivered = Vec::with_capacity(non_vision.len() + visions.len());
        let (mut nv_idx, mut v_idx) = (0usize, 0usize);
        while nv_idx < non_vision.len() || v_idx < visions.len() {
            let take_nv = if nv_idx == non_vision.len() {
                false
            } else if v_idx == visions.len() {
                true
            } else {
                r.below(2) == 0
            };
            if take_nv {
                delivered.push(non_vision[nv_idx].clone());
                nv_idx += 1;
            } else {
                delivered.push(visions[v_idx].clone());
                v_idx += 1;
            }
        }

        let mut ooo_island = IslandState::new(format!("ooo-{seed}")).unwrap();
        let mut ooo_seq = 0u64;
        for step in &delivered {
            apply_step(&mut ooo_island, step, &mut ooo_seq);
        }

        for pt in [a, b, c] {
            let chron_cell = chron_island.cell(pt);
            let ooo_cell = ooo_island.cell(pt);
            if !matches!(chron_cell, CellState::Empty { .. }) {
                assert!(
                    !matches!(ooo_cell, CellState::Empty { .. }),
                    "seed {seed}: out-of-order became Empty at {pt:?} (chron={chron_cell:?}, ooo={ooo_cell:?})\nchrono={chrono:?}\ndelivered={delivered:?}"
                );
            }
        }
    }

    // Part D: Full arbitrary Fisher-Yates permutation of ALL events (multi-cell PlaceBench,
    // single-cell PlaceSingle, and Vision observations on a/b/c without any delivery order
    // restriction between placements and vision).
    for seed in 0..1_000u64 {
        let mut r = Rng::new(seed + 0xDEAD);
        let mut events = Vec::new();
        let bench_ts = 20 + u64::from(r.below(8)) * 5;
        events.push(Step::PlaceBench {
            id: "m0".into(),
            at: a,
            ts: bench_ts,
        });
        if r.below(2) == 0 {
            let single_ts = 20 + u64::from(r.below(8)) * 5;
            let single_at = if r.below(2) == 0 { c } else { b };
            events.push(Step::PlaceSingle {
                id: "s0".into(),
                at: single_at,
                ts: single_ts,
            });
        }
        for _ in 0..(4 + r.below(10)) {
            let ts = 10 + u64::from(r.below(14)) * 5;
            let state = match r.below(5) {
                0..=1 => VisionCellState::Empty,
                2..=3 => VisionCellState::Unknown,
                _ => VisionCellState::Occupied,
            };
            events.push(Step::Vision {
                at: [a, b, c][r.below(3) as usize],
                state,
                ts,
            });
        }

        let mut chrono = events.clone();
        chrono.sort_by_key(|s| (s.ts(), s.kind_order()));
        let mut chron_island = IslandState::new(format!("full-chron-{seed}")).unwrap();
        let mut seq = 0u64;
        for step in &chrono {
            apply_step(&mut chron_island, step, &mut seq);
        }

        let mut shuffled = events;
        for i in (1..shuffled.len()).rev() {
            let j = r.below((i + 1) as u32) as usize;
            shuffled.swap(i, j);
        }
        let mut ooo_island = IslandState::new(format!("full-ooo-{seed}")).unwrap();
        let mut ooo_seq = 0u64;
        for step in &shuffled {
            apply_step(&mut ooo_island, step, &mut ooo_seq);
        }

        for pt in [a, b, c] {
            let chron_cell = chron_island.cell(pt);
            let ooo_cell = ooo_island.cell(pt);
            if !matches!(chron_cell, CellState::Empty { .. }) {
                assert!(
                    !matches!(ooo_cell, CellState::Empty { .. }),
                    "seed {seed}: full-permutation out-of-order became Empty at {pt:?} (chron={chron_cell:?}, ooo={ooo_cell:?})\nchrono={chrono:?}\nshuffled={shuffled:?}"
                );
            }
        }
    }
}

#[test]
fn island_digest_covers_entity_attributes_and_watermarks() {
    let cat = catalog();
    let p = IslandPoint::new(0, 0, 0);

    let make =
        |placeable_id: &str, rot: RotationDeg, paint: Vec<Paint>, valid_until: Option<u64>| {
            let mut s = IslandState::new("digest-entity-check").unwrap();
            assert_recorded(
                s.record_confirmed_placement(
                    &cat,
                    ConfirmedPlacement {
                        entity_id: "e0".into(),
                        placeable_id: placeable_id.into(),
                        at: p,
                        rotation_deg: rot,
                        paint,
                        evidence: confirmed_evidence(1, 20, valid_until),
                    },
                )
                .unwrap(),
            );
            s
        };

    let base = make(
        "blk_paint_tile",
        RotationDeg::D0,
        vec![Paint {
            part: 1,
            color: Some("#112233".into()),
            pattern: None,
        }],
        Some(100),
    );
    let diff_placeable = make("blk_brick", RotationDeg::D0, vec![], Some(100));
    let diff_rot = make(
        "blk_paint_tile",
        RotationDeg::D90,
        vec![Paint {
            part: 1,
            color: Some("#112233".into()),
            pattern: None,
        }],
        Some(100),
    );
    let diff_paint = make(
        "blk_paint_tile",
        RotationDeg::D0,
        vec![Paint {
            part: 1,
            color: Some("#445566".into()),
            pattern: None,
        }],
        Some(100),
    );
    let diff_expiry = make(
        "blk_paint_tile",
        RotationDeg::D0,
        vec![Paint {
            part: 1,
            color: Some("#112233".into()),
            pattern: None,
        }],
        Some(200),
    );

    let mut bp = ground();
    bp.bounds.size = dims(1, 1, 1);
    bp.fills[0].bounds.size = dims(1, 1, 1);
    bp.fills[0].placeable_id = "blk_paint_tile".into();
    bp.fills[0].paint = vec![Paint {
        part: 1,
        color: Some("#112233".into()),
        pattern: None,
    }];
    let cand = OperationCandidate::project(&bp, &cat, &base, p, 50).unwrap();

    for (label, other) in [
        ("placeable", diff_placeable),
        ("rotation", diff_rot),
        ("paint", diff_paint),
        ("valid_until", diff_expiry),
    ] {
        assert_eq!(other.revision(), base.revision(), "{label}: same revision");
        assert_ne!(
            other.content_digest(),
            base.content_digest(),
            "{label}: entity attribute change must change island content_digest"
        );
        let ctx = ExecutionContext {
            blueprint: &bp,
            catalog: &cat,
            island: &other,
            placement_anchor: p,
            logical_time: 50,
        };
        assert_eq!(
            cand.verify_binding(&ctx).unwrap_err().code,
            StateCode::IslandDigestMismatch.as_str(),
            "{label}"
        );
    }

    // Same-revision fork differing ONLY in per-cell `latest_evidence_at` (30 vs 40) must
    // yield distinct island digests and fail candidate binding with IslandDigestMismatch.
    let mut wm_30 = base.clone();
    wm_30
        .apply_vision_observation(vision_obs(p, VisionCellState::Occupied, 30, Some(300)))
        .unwrap();
    let mut wm_40 = base.clone();
    wm_40
        .apply_vision_observation(vision_obs(p, VisionCellState::Occupied, 40, Some(300)))
        .unwrap();
    assert_eq!(wm_30.revision(), wm_40.revision());
    assert_eq!(wm_30.cell(p), wm_40.cell(p));
    assert_eq!(wm_30.latest_evidence_at(p), Some(30));
    assert_eq!(wm_40.latest_evidence_at(p), Some(40));
    assert_ne!(wm_30.content_digest(), wm_40.content_digest());
    let cand_wm30 = OperationCandidate::project(&bp, &cat, &wm_30, p, 50).unwrap();
    assert_eq!(
        cand_wm30
            .verify_binding(&ExecutionContext {
                blueprint: &bp,
                catalog: &cat,
                island: &wm_40,
                placement_anchor: p,
                logical_time: 50,
            })
            .unwrap_err()
            .code,
        StateCode::IslandDigestMismatch.as_str()
    );
}

#[test]
fn preflight_cell_limit_counts_must_be_empty_before_diagnose() {
    let cat = catalog();
    let island = IslandState::new("preflight-empty-zone").unwrap();
    let mut bp = ground();
    bp.fills.clear();
    // Invalid header would fail diagnose() with InvalidBlueprint if preflight skipped MustBeEmpty.
    bp.schema_version = "broken".into();
    bp.bounds = GridBox {
        min: pt(0, 0, 0),
        size: dims(100_000, 1, 100_000),
    };
    bp.zones.push(Zone {
        kind: ZoneKind::MustBeEmpty,
        bounds: GridBox {
            min: pt(0, 0, 0),
            size: dims(100_000, 1, 100_000),
        },
    });
    let err =
        OperationCandidate::project(&bp, &cat, &island, IslandPoint::new(0, 0, 0), 1).unwrap_err();
    assert_eq!(err.code, StateCode::ProjectionLimitExceeded.as_str());
}

#[test]
fn placement_evidence_exact_expiry_boundary_in_project_and_authorize() {
    let cat = catalog();
    let anchor = IslandPoint::new(0, 0, 0);
    let mut bp = ground();
    bp.bounds.size = dims(1, 1, 1);
    bp.fills[0].bounds.size = dims(1, 1, 1);

    let mut island = IslandState::new("exact-placement-expiry").unwrap();
    let ev = confirmed_evidence(1, 10, Some(100));
    assert!(!ev.is_fresh_at(9));
    assert!(ev.is_fresh_at(10));
    assert!(ev.is_fresh_at(100));
    assert!(!ev.is_fresh_at(101));

    assert_recorded(
        island
            .record_confirmed_placement(
                &cat,
                ConfirmedPlacement {
                    entity_id: "brick-exact".into(),
                    placeable_id: "blk_brick".into(),
                    at: anchor,
                    rotation_deg: RotationDeg::D0,
                    paint: vec![],
                    evidence: ev,
                },
            )
            .unwrap(),
    );

    // Exact valid_until (t=100): Satisfied & authorized.
    let cand_at_edge = OperationCandidate::project(&bp, &cat, &island, anchor, 100).unwrap();
    assert_eq!(cand_at_edge.summary().satisfied, 1);
    assert_eq!(cand_at_edge.binding().valid_until, Some(100));
    let ctx_100 = ExecutionContext {
        blueprint: &bp,
        catalog: &cat,
        island: &island,
        placement_anchor: anchor,
        logical_time: 100,
    };
    cand_at_edge.verify_binding(&ctx_100).unwrap();
    let exec = cand_at_edge
        .authorize(ExecutionTarget::OfflineSimulation, &ctx_100)
        .unwrap();
    exec.verify_binding(&ctx_100).unwrap();

    // One tick past valid_until (t=101): binding expired and re-projection is NeedsVerification.
    let ctx_101 = ExecutionContext {
        logical_time: 101,
        ..ctx_100
    };
    assert_eq!(
        cand_at_edge.verify_binding(&ctx_101).unwrap_err().code,
        StateCode::CandidateEvidenceExpired.as_str()
    );
    assert_eq!(
        exec.verify_binding(&ctx_101).unwrap_err().code,
        StateCode::CandidateEvidenceExpired.as_str()
    );
    let cand_expired = OperationCandidate::project(&bp, &cat, &island, anchor, 101).unwrap();
    assert_eq!(cand_expired.summary().needs_verification, 1);
    assert_eq!(
        cand_expired.cells()[0].reason,
        ProjectionReasonCode::EvidenceExpired
    );
}

#[test]
fn p2_counterexample_stale_multi_cell_placement_downgrades_non_newer_cells() {
    let cat = catalog();
    let a = IslandPoint::new(0, 0, 0);
    let b = IslandPoint::new(1, 0, 0);
    let mut bp = ground();
    bp.fills.clear();
    bp.bounds = GridBox {
        min: pt(0, 0, 0),
        size: dims(2, 1, 1),
    };
    bp.entities.push(Entity {
        uid: "bench-0".into(),
        placeable_id: "furn_bench_2x1x1".into(),
        at: pt(0, 0, 0),
        rotation_deg: RotationDeg::D0,
        paint: vec![],
        attach: None,
        fine_offset: None,
        support_entity_uid: None,
    });

    for newer_state in [VisionCellState::Empty, VisionCellState::Occupied] {
        let mut island = IslandState::new("p2-stale-bench").unwrap();
        // t=10: both A and B observed Empty.
        island
            .apply_vision_batch(&[
                vision_obs(a, VisionCellState::Empty, 10, Some(200)),
                vision_obs(b, VisionCellState::Empty, 10, Some(200)),
            ])
            .unwrap();
        // t=25: vision on A arrives before t=20 confirmed placement of bench (A, B).
        island
            .apply_vision_observation(vision_obs(a, newer_state, 25, Some(200)))
            .unwrap();

        let rev_before = island.revision();
        let outcome = island
            .record_confirmed_placement(
                &cat,
                ConfirmedPlacement {
                    entity_id: "bench-0".into(),
                    placeable_id: "furn_bench_2x1x1".into(),
                    at: a,
                    rotation_deg: RotationDeg::D0,
                    paint: vec![],
                    evidence: confirmed_evidence(1, 20, Some(150)),
                },
            )
            .unwrap();
        assert_eq!(
            outcome,
            PlacementOutcome::StaleDowngraded {
                revision: rev_before + 1
            },
            "{newer_state:?}: stale multi-cell confirmation must return StaleDowngraded and bump revision"
        );
        assert_eq!(island.revision(), rev_before + 1);

        assert!(
            island.entity("bench-0").is_none(),
            "{newer_state:?}: stale confirmation must not register KnownEntity"
        );
        // Cell A had t=25 > 20, so A must stay untouched.
        assert_eq!(island.latest_evidence_at(a), Some(25));
        match newer_state {
            VisionCellState::Empty => {
                assert!(matches!(island.cell(a), CellState::Empty { .. }));
            }
            VisionCellState::Occupied => {
                assert!(matches!(island.cell(a), CellState::OccupiedUnknown { .. }));
            }
            VisionCellState::Unknown => unreachable!(),
        }
        // Cell B had t=10 <= 20, so B must be downgraded to Unknown at t=20.
        assert_eq!(
            island.cell(b),
            CellState::Unknown { evidence: None },
            "{newer_state:?}: cell B must be downgraded to Unknown instead of remaining Empty"
        );
        assert_eq!(island.latest_evidence_at(b), Some(20));

        // Bench must NOT be authorized for re-placement.
        let cand = OperationCandidate::project(&bp, &cat, &island, a, 30).unwrap();
        let ctx = ExecutionContext {
            blueprint: &bp,
            catalog: &cat,
            island: &island,
            placement_anchor: a,
            logical_time: 30,
        };
        let auth_err = cand
            .authorize(ExecutionTarget::OfflineSimulation, &ctx)
            .unwrap_err();
        let expected_code = match newer_state {
            VisionCellState::Empty => StateCode::CandidateNeedsVerification.as_str(),
            VisionCellState::Occupied => StateCode::CandidateHasConflicts.as_str(),
            VisionCellState::Unknown => unreachable!(),
        };
        assert_eq!(
            auth_err.code, expected_code,
            "{newer_state:?}: stale bench must not remain buildable"
        );

        // Delayed Empty at t=15 or t=20 on B must remain blocked by the t=20 watermark;
        // strictly newer t=21 Empty on B recovers cleanly.
        for delayed_t in [15u64, 20u64] {
            island
                .apply_vision_observation(vision_obs(
                    b,
                    VisionCellState::Empty,
                    delayed_t,
                    Some(200),
                ))
                .unwrap();
            assert_eq!(island.cell(b), CellState::Unknown { evidence: None });
            assert_eq!(island.latest_evidence_at(b), Some(20));
        }
        island
            .apply_vision_observation(vision_obs(b, VisionCellState::Empty, 21, Some(200)))
            .unwrap();
        assert!(matches!(island.cell(b), CellState::Empty { .. }));
        assert_eq!(island.latest_evidence_at(b), Some(21));
    }
}

#[test]
fn same_timestamp_confirmed_placement_is_recorded() {
    let cat = catalog();
    let a = IslandPoint::new(0, 0, 0);
    let b = IslandPoint::new(1, 0, 0);
    let c = IslandPoint::new(5, 0, 0);

    // Single-cell: confirmed_at == latest_evidence_at must succeed as Recorded.
    let mut single = IslandState::new("same-ts-single").unwrap();
    single
        .apply_vision_observation(vision_obs(c, VisionCellState::Empty, 20, Some(200)))
        .unwrap();
    let rev = single.revision();
    let outcome = single
        .record_confirmed_placement(
            &cat,
            ConfirmedPlacement {
                entity_id: "brick-eq".into(),
                placeable_id: "blk_brick".into(),
                at: c,
                rotation_deg: RotationDeg::D0,
                paint: vec![],
                evidence: confirmed_evidence(1, 20, Some(150)),
            },
        )
        .unwrap();
    assert_eq!(outcome, PlacementOutcome::Recorded { revision: rev + 1 });
    assert!(single.entity("brick-eq").is_some());
    assert!(matches!(single.cell(c), CellState::OccupiedKnown(_)));
    assert_eq!(single.latest_evidence_at(c), Some(20));

    // Multi-cell: anchor at t=10, non-anchor at t=20, confirmed_at == 20 must succeed as Recorded.
    let mut multi = IslandState::new("same-ts-multi").unwrap();
    multi
        .apply_vision_batch(&[
            vision_obs(a, VisionCellState::Empty, 10, Some(200)),
            vision_obs(b, VisionCellState::Empty, 20, Some(200)),
        ])
        .unwrap();
    let rev = multi.revision();
    let outcome = multi
        .record_confirmed_placement(
            &cat,
            ConfirmedPlacement {
                entity_id: "bench-eq".into(),
                placeable_id: "furn_bench_2x1x1".into(),
                at: a,
                rotation_deg: RotationDeg::D0,
                paint: vec![],
                evidence: confirmed_evidence(2, 20, Some(150)),
            },
        )
        .unwrap();
    assert_eq!(outcome, PlacementOutcome::Recorded { revision: rev + 1 });
    assert!(multi.entity("bench-eq").is_some());
    assert!(matches!(multi.cell(a), CellState::OccupiedKnown(_)));
    assert!(matches!(multi.cell(b), CellState::OccupiedKnown(_)));
    assert_eq!(multi.latest_evidence_at(a), Some(20));
    assert_eq!(multi.latest_evidence_at(b), Some(20));
}

#[test]
fn stale_check_inspects_non_anchor_footprint_cells() {
    let cat = catalog();
    let a = IslandPoint::new(0, 0, 0);
    let b = IslandPoint::new(1, 0, 0);

    for newer_state in [VisionCellState::Empty, VisionCellState::Occupied] {
        let mut island = IslandState::new("stale-non-anchor").unwrap();
        // Anchor A has older evidence (t=10 <= 20), while non-anchor B has strictly newer evidence (t=25 > 20).
        island
            .apply_vision_batch(&[
                vision_obs(a, VisionCellState::Empty, 10, Some(200)),
                vision_obs(b, newer_state, 25, Some(200)),
            ])
            .unwrap();
        let rev_before = island.revision();

        let outcome = island
            .record_confirmed_placement(
                &cat,
                ConfirmedPlacement {
                    entity_id: "bench-non-anchor".into(),
                    placeable_id: "furn_bench_2x1x1".into(),
                    at: a,
                    rotation_deg: RotationDeg::D0,
                    paint: vec![],
                    evidence: confirmed_evidence(1, 20, Some(150)),
                },
            )
            .unwrap();
        assert_eq!(
            outcome,
            PlacementOutcome::StaleDowngraded {
                revision: rev_before + 1
            },
            "{newer_state:?}: newer evidence on non-anchor cell B must mark placement stale"
        );
        assert!(island.entity("bench-non-anchor").is_none());
        // Anchor A (t=10 <= 20) is downgraded to Unknown at t=20; non-anchor B (t=25 > 20) stays unchanged.
        assert_eq!(island.cell(a), CellState::Unknown { evidence: None });
        assert_eq!(island.latest_evidence_at(a), Some(20));
        assert_eq!(island.latest_evidence_at(b), Some(25));
        match newer_state {
            VisionCellState::Empty => {
                assert!(matches!(island.cell(b), CellState::Empty { .. }));
            }
            VisionCellState::Occupied => {
                assert!(matches!(island.cell(b), CellState::OccupiedUnknown { .. }));
            }
            VisionCellState::Unknown => unreachable!(),
        }
    }
}

#[test]
fn stale_multi_cell_placement_edge_cases_and_error_atomicity() {
    let cat = catalog();
    let a = IslandPoint::new(0, 0, 0);
    let b = IslandPoint::new(1, 0, 0);

    // 1. Sibling B has NO prior evidence: stale downgrade still records watermark t=20 on B
    //    and bumps revision so a later delayed Empty(10) or Empty(20) on B is blocked.
    let mut unseen_sibling = IslandState::new("stale-unseen-sibling").unwrap();
    unseen_sibling
        .apply_vision_observation(vision_obs(a, VisionCellState::Empty, 25, Some(200)))
        .unwrap();
    let rev0 = unseen_sibling.revision();
    let outcome = unseen_sibling
        .record_confirmed_placement(
            &cat,
            ConfirmedPlacement {
                entity_id: "bench-unseen".into(),
                placeable_id: "furn_bench_2x1x1".into(),
                at: a,
                rotation_deg: RotationDeg::D0,
                paint: vec![],
                evidence: confirmed_evidence(1, 20, Some(150)),
            },
        )
        .unwrap();
    assert_eq!(
        outcome,
        PlacementOutcome::StaleDowngraded { revision: rev0 + 1 }
    );
    assert_eq!(
        unseen_sibling.cell(b),
        CellState::Unknown { evidence: None }
    );
    assert_eq!(unseen_sibling.latest_evidence_at(b), Some(20));

    // Repeating the same stale confirmation when B is already Unknown at t=20 is a revision no-op.
    let before_repeat = unseen_sibling.clone();
    let repeat = unseen_sibling
        .record_confirmed_placement(
            &cat,
            ConfirmedPlacement {
                entity_id: "bench-unseen".into(),
                placeable_id: "furn_bench_2x1x1".into(),
                at: a,
                rotation_deg: RotationDeg::D0,
                paint: vec![],
                evidence: confirmed_evidence(2, 20, Some(150)),
            },
        )
        .unwrap();
    assert_eq!(
        repeat,
        PlacementOutcome::StaleDowngraded {
            revision: before_repeat.revision()
        }
    );
    assert_eq!(unseen_sibling, before_repeat);

    // Delayed Empty(10) on B is rejected because B now carries watermark t=20.
    unseen_sibling
        .apply_vision_observation(vision_obs(b, VisionCellState::Empty, 10, Some(200)))
        .unwrap();
    assert_eq!(
        unseen_sibling.cell(b),
        CellState::Unknown { evidence: None }
    );

    // 2. Sibling B has equal-timestamp Empty(20): stale downgrade still downgrades B to Unknown(20).
    let mut eq_sibling = IslandState::new("stale-eq-sibling").unwrap();
    eq_sibling
        .apply_vision_batch(&[
            vision_obs(a, VisionCellState::Empty, 25, Some(200)),
            vision_obs(b, VisionCellState::Empty, 20, Some(200)),
        ])
        .unwrap();
    let rev0 = eq_sibling.revision();
    let outcome = eq_sibling
        .record_confirmed_placement(
            &cat,
            ConfirmedPlacement {
                entity_id: "bench-eq-sib".into(),
                placeable_id: "furn_bench_2x1x1".into(),
                at: a,
                rotation_deg: RotationDeg::D0,
                paint: vec![],
                evidence: confirmed_evidence(1, 20, Some(150)),
            },
        )
        .unwrap();
    assert_eq!(
        outcome,
        PlacementOutcome::StaleDowngraded { revision: rev0 + 1 }
    );
    assert_eq!(eq_sibling.cell(b), CellState::Unknown { evidence: None });
    assert_eq!(eq_sibling.latest_evidence_at(b), Some(20));

    // 3. Input errors (disallowed rotation, invalid paint, duplicate entity_id, or OccupiedKnown
    //    at watermark <= confirmed_at) must return Err and leave IslandState completely unchanged,
    //    even when another footprint cell has strictly newer evidence.
    let mut err_island = IslandState::new("stale-error-atomic").unwrap();
    err_island
        .apply_vision_batch(&[
            vision_obs(a, VisionCellState::Empty, 25, Some(200)),
            vision_obs(b, VisionCellState::Empty, 10, Some(200)),
        ])
        .unwrap();
    let placed = err_island
        .record_confirmed_placement(
            &cat,
            ConfirmedPlacement {
                entity_id: "existing-at-b".into(),
                placeable_id: "blk_brick".into(),
                at: b,
                rotation_deg: RotationDeg::D0,
                paint: vec![],
                evidence: confirmed_evidence(1, 15, Some(150)),
            },
        )
        .unwrap();
    assert!(matches!(placed, PlacementOutcome::Recorded { .. }));
    let snapshot = err_island.clone();

    // Cell A is stale (25 > 20), cell B is OccupiedKnown at t=15 <= 20 -> CellAlreadyOccupied, unchanged.
    let err = err_island
        .record_confirmed_placement(
            &cat,
            ConfirmedPlacement {
                entity_id: "overlap-stale".into(),
                placeable_id: "furn_bench_2x1x1".into(),
                at: a,
                rotation_deg: RotationDeg::D0,
                paint: vec![],
                evidence: confirmed_evidence(2, 20, Some(150)),
            },
        )
        .unwrap_err();
    assert_eq!(err.code, StateCode::CellAlreadyOccupied.as_str());
    assert_eq!(err_island, snapshot);

    // Duplicate entity_id alongside stale footprint -> DuplicateEntityId, unchanged.
    let err = err_island
        .record_confirmed_placement(
            &cat,
            ConfirmedPlacement {
                entity_id: "existing-at-b".into(),
                placeable_id: "furn_bench_2x1x1".into(),
                at: a,
                rotation_deg: RotationDeg::D0,
                paint: vec![],
                evidence: confirmed_evidence(3, 20, Some(150)),
            },
        )
        .unwrap_err();
    assert_eq!(err.code, StateCode::DuplicateEntityId.as_str());
    assert_eq!(err_island, snapshot);

    // Invalid paint alongside stale footprint -> InvalidPaint, unchanged.
    let err = err_island
        .record_confirmed_placement(
            &cat,
            ConfirmedPlacement {
                entity_id: "bad-paint-stale".into(),
                placeable_id: "furn_bench_2x1x1".into(),
                at: a,
                rotation_deg: RotationDeg::D0,
                paint: vec![Paint {
                    part: 99,
                    color: Some("#112233".into()),
                    pattern: None,
                }],
                evidence: confirmed_evidence(4, 20, Some(150)),
            },
        )
        .unwrap_err();
    assert_eq!(err.code, StateCode::InvalidPaint.as_str());
    assert_eq!(err_island, snapshot);

    // 4. Stale confirmation overlapping a NEWER OccupiedKnown (t=30 > 20) at B returns
    //    StaleDowngraded, keeps B's OccupiedKnown intact, and downgrades A (t=10 <= 20) to Unknown(20).
    let mut newer_known = IslandState::new("stale-over-newer-known").unwrap();
    newer_known
        .apply_vision_batch(&[
            vision_obs(a, VisionCellState::Empty, 10, Some(200)),
            vision_obs(b, VisionCellState::Empty, 10, Some(200)),
        ])
        .unwrap();
    let placed_b = newer_known
        .record_confirmed_placement(
            &cat,
            ConfirmedPlacement {
                entity_id: "newer-brick".into(),
                placeable_id: "blk_brick".into(),
                at: b,
                rotation_deg: RotationDeg::D0,
                paint: vec![],
                evidence: confirmed_evidence(1, 30, Some(200)),
            },
        )
        .unwrap();
    assert!(matches!(placed_b, PlacementOutcome::Recorded { .. }));
    let rev_before = newer_known.revision();

    let outcome = newer_known
        .record_confirmed_placement(
            &cat,
            ConfirmedPlacement {
                entity_id: "old-bench".into(),
                placeable_id: "furn_bench_2x1x1".into(),
                at: a,
                rotation_deg: RotationDeg::D0,
                paint: vec![],
                evidence: confirmed_evidence(2, 20, Some(150)),
            },
        )
        .unwrap();
    assert_eq!(
        outcome,
        PlacementOutcome::StaleDowngraded {
            revision: rev_before + 1
        }
    );
    assert!(newer_known.entity("old-bench").is_none());
    assert!(newer_known.entity("newer-brick").is_some());
    assert!(matches!(newer_known.cell(b), CellState::OccupiedKnown(_)));
    assert_eq!(newer_known.latest_evidence_at(b), Some(30));
    assert_eq!(newer_known.cell(a), CellState::Unknown { evidence: None });
    assert_eq!(newer_known.latest_evidence_at(a), Some(20));
}
