//! Stable machine-readable diagnostic and capability codes.

macro_rules! define_codes {
    ($name:ident { $( $variant:ident => $value:literal ),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name { $( $variant ),+ }
        impl $name {
            pub const ALL: &'static [Self] = &[ $( Self::$variant ),+ ];
            pub const fn as_str(self) -> &'static str {
                match self { $( Self::$variant => $value ),+ }
            }
            pub const fn strings() -> &'static [&'static str] {
                &[ $( $value ),+ ]
            }
        }
    };
}

define_codes!(IssueCode {
    FileNotFound => "file_not_found", FilePermissionDenied => "file_permission_denied", FileReadFailed => "file_read_failed", FileTooLarge => "file_too_large",
    PackPathForbidden => "pack_path_forbidden", PackNotReadable => "pack_not_readable", PackTooLarge => "pack_too_large", PackTooManyFiles => "pack_too_many_files",
    BlueprintTooLarge => "blueprint_too_large", CatalogNotOpen => "catalog_not_open", CatalogRefMismatch => "catalog_ref_mismatch", FileWriteDenied => "file_write_denied", DiskFull => "disk_full", FileWriteFailed => "file_write_failed",
    InvalidJson => "invalid_json", InvalidUnicode => "invalid_unicode", JsonDepth => "json_depth", DuplicateJsonKey => "duplicate_json_key", SchemaKeyMismatch => "schema_key_mismatch", RedlineUrlMedia => "redline_url_media",
    CoordinateSystemMismatch => "coordinate_system_mismatch", SourceIdentityMismatch => "source_identity_mismatch", LicenseMismatch => "license_mismatch", UnknownFieldForbidden => "unknown_field_forbidden", AssetKeyInvalid => "asset_key_invalid", FootprintMismatch => "footprint_mismatch", RotationModeMismatch => "rotation_mode_mismatch", RotationBoundsMismatch => "rotation_bounds_mismatch", PermissionMatrix => "permission_matrix", CrossTableDuplicateId => "cross_table_duplicate_id", RecipeIndexMismatch => "recipe_index_mismatch", AcquisitionRecipeMismatch => "acquisition_recipe_mismatch",
    InvalidHeader => "invalid_header", BoundsInvalid => "bounds_invalid", BoundsOverflow => "bounds_overflow", AnchorOutOfBounds => "anchor_out_of_bounds", OutOfBounds => "out_of_bounds", GeometryConflict => "geometry_conflict", PlaceableMissing => "placeable_missing", FillRequiresUnitPlaceable => "fill_requires_unit_placeable", RotationNotAllowed => "rotation_not_allowed", InvalidUid => "invalid_uid", SupportReferenceInvalid => "support_reference_invalid", PaintPartInvalid => "paint_part_invalid", PaintEmpty => "paint_empty", PaintColorInvalid => "paint_color_invalid", PaintPatternInvalid => "paint_pattern_invalid", PaintSlotInvalid => "paint_slot_invalid", ZoneConflict => "zone_conflict", KeepOverlap => "keep_overlap", MustBeEmptyOverlap => "must_be_empty_overlap"
});

define_codes!(LimitCode {
    EmptyBlueprint => "empty_blueprint", CatalogRefMismatch => "catalog_ref_mismatch", InvalidBlueprint => "invalid_blueprint", UnverifiedExtension => "unverified_extension", RotationUnverified => "rotation_unverified", AutoBuildDisabled => "auto_build_disabled", MultiPartSet => "multi_part_set", InstallTypeUnsupported => "install_type_unsupported", VerificationInsufficient => "verification_insufficient"
});

define_codes!(StateCode {
    InvalidIslandId => "invalid_island_id",
    InvalidLandmarkId => "invalid_landmark_id",
    InvalidLandmarkLabel => "invalid_landmark_label",
    LandmarkNotFound => "landmark_not_found",
    InvalidEntityId => "invalid_entity_id",
    DuplicateEntityId => "duplicate_entity_id",
    EntityNotFound => "entity_not_found",
    InvalidItemId => "invalid_item_id",
    InvalidEvidence => "invalid_evidence",
    StaleEvidence => "stale_evidence",
    PlacementNotConfirmed => "placement_not_confirmed",
    PlaceableNotFound => "placeable_not_found",
    RotationNotAllowed => "rotation_not_allowed",
    InvalidPaint => "invalid_paint",
    CellAlreadyOccupied => "cell_already_occupied",
    DuplicateObservationCell => "duplicate_observation_cell",
    CoordinateOverflow => "coordinate_overflow",
    RevisionOverflow => "revision_overflow",
    RedlineUrlMedia => "redline_url_media",
    InvalidJson => "invalid_json",
    InvalidBlueprint => "invalid_blueprint",
    IslandIdMismatch => "island_id_mismatch",
    IslandRevisionMismatch => "island_revision_mismatch",
    IslandDigestMismatch => "island_digest_mismatch",
    BlueprintDigestMismatch => "blueprint_digest_mismatch",
    CatalogIdMismatch => "catalog_id_mismatch",
    CatalogVersionMismatch => "catalog_version_mismatch",
    CatalogDigestMismatch => "catalog_digest_mismatch",
    PlacementAnchorMismatch => "placement_anchor_mismatch",
    ViewOnlyNotExecutable => "view_only_not_executable",
    OfflineSampleHardwareForbidden => "offline_sample_hardware_forbidden",
    CandidateHasConflicts => "candidate_has_conflicts",
    CandidateNeedsVerification => "candidate_needs_verification",
    ProjectionLimitExceeded => "projection_limit_exceeded",
    CandidateTimeRegression => "candidate_time_regression",
    CandidateEvidenceExpired => "candidate_evidence_expired"
});

define_codes!(ProjectionReasonCode {
    OccupiedKnownMatches => "occupied_known_matches",
    MustBeEmptySatisfied => "must_be_empty_satisfied",
    CellEmptyReady => "cell_empty_ready",
    CellUnknown => "cell_unknown",
    EvidenceExpired => "evidence_expired",
    EntityFootprintNeedsVerification => "entity_footprint_needs_verification",
    CatalogRefMismatch => "catalog_ref_mismatch",
    CellOccupiedUnknown => "cell_occupied_unknown",
    PlaceableMismatch => "placeable_mismatch",
    PositionMismatch => "position_mismatch",
    RotationMismatch => "rotation_mismatch",
    PaintMismatch => "paint_mismatch",
    EntityFootprintConflict => "entity_footprint_conflict",
    MustBeEmptyOccupiedUnknown => "must_be_empty_occupied_unknown",
    MustBeEmptyOccupiedKnown => "must_be_empty_occupied_known"
});

impl serde::Serialize for ProjectionReasonCode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}
