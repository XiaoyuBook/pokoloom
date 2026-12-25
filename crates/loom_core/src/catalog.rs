use crate::{codes::IssueCode, json};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub const SCHEMA_VERSION: &str = "1.0.0";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogError {
    pub class: &'static str,
    pub code: &'static str,
    pub message: String,
}
impl CatalogError {
    fn format(code: IssueCode, context: impl Into<String>) -> Self {
        Self {
            class: "format",
            code: code.as_str(),
            message: context.into(),
        }
    }
    fn compliance(code: IssueCode, context: impl Into<String>) -> Self {
        Self {
            class: "compliance",
            code: code.as_str(),
            message: context.into(),
        }
    }
}
impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}: {}", self.class, self.code, self.message)
    }
}
impl std::error::Error for CatalogError {}

// Unlike a default Option field, a nullable catalog field must still be present.
fn required_nullable<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    de: D,
) -> Result<Option<T>, D::Error> {
    Option::deserialize(de)
}

/// Only the strict loader can construct this immutable, validated snapshot.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Catalog(CatalogData);
impl std::ops::Deref for Catalog {
    type Target = CatalogData;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CatalogData {
    pub schema_version: String,
    pub catalog_id: String,
    pub catalog_version: String,
    pub coordinate_system: CoordinateSystem,
    pub geometry_authority: String,
    pub items: Vec<Item>,
    pub placeables: Vec<Placeable>,
    pub recipes: Vec<Recipe>,
    pub sources: Vec<Source>,
    #[serde(skip)]
    pub(crate) cached_content_digest: Option<crate::digest::ContentDigest>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CoordinateSystem {
    pub axes: Vec<String>,
    pub units: String,
    pub rotations_deg: Vec<u16>,
    pub rotation_axis: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub id: String,
    pub asset_key: String,
    pub acquisition_status: String,
    pub official_id: String,
    pub names: Names,
    #[serde(deserialize_with = "required_nullable")]
    pub category: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub disambiguation: Option<String>,
    pub tags: Vec<String>,
    pub searchable: bool,
    pub recipe_ids: Vec<String>,
    pub provenance: Provenance,
    pub unknown_fields: BTreeMap<String, Value>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Placeable {
    pub id: String,
    pub asset_key: String,
    pub acquisition_status: String,
    pub official_id: String,
    pub names: Names,
    #[serde(deserialize_with = "required_nullable")]
    pub category: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub disambiguation: Option<String>,
    pub tags: Vec<String>,
    pub searchable: bool,
    pub dimensions: Dimensions,
    #[serde(deserialize_with = "required_nullable")]
    pub terrain_class: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub collision_solid: Option<bool>,
    #[serde(deserialize_with = "required_nullable")]
    pub building_dimensions: Option<Dimensions>,
    pub footprint_cells: u64,
    pub rotation: Rotation,
    pub placement_support: PlacementSupport,
    pub linking: Linking,
    pub paint_parts: Vec<u32>,
    pub pattern_parts: Vec<u32>,
    pub recipe_ids: Vec<String>,
    pub provenance: Provenance,
    pub verification: Verification,
    pub unknown_fields: BTreeMap<String, Value>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Dimensions {
    pub width: u32,
    pub height: u32,
    pub depth: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Rotation {
    pub mode: String,
    #[serde(deserialize_with = "required_nullable")]
    pub allowed_rotations: Option<Vec<u16>>,
    pub bounds_by_deg: BTreeMap<String, Dimensions>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PlacementSupport {
    pub auto_build_supported: bool,
    pub install_type: String,
    #[serde(deserialize_with = "required_nullable")]
    pub unsupported_reason: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Linking {
    pub adjustable: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Verification {
    pub level: String,
    #[serde(deserialize_with = "required_nullable")]
    pub notes: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub license: String,
    pub source_id: String,
    pub source_record_id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub id: String,
    #[serde(deserialize_with = "required_nullable")]
    pub source_recipe_no: Option<String>,
    pub method: String,
    pub output_item_id: String,
    pub output_quantity: u64,
    pub ingredients: Vec<Ingredient>,
    pub provenance: Provenance,
    pub unknown_fields: BTreeMap<String, Value>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Ingredient {
    #[serde(deserialize_with = "required_nullable")]
    pub item_id: Option<String>,
    pub kind: String,
    pub quantity: u64,
    #[serde(deserialize_with = "required_nullable")]
    pub wildcard_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub source_id: String,
    pub name: String,
    pub kind: String,
    pub license: String,
    #[serde(deserialize_with = "required_nullable")]
    pub upstream_repo: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub upstream_commit: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub attribution: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub notes: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Names {
    pub zh: String,
    #[serde(deserialize_with = "required_nullable")]
    pub ja: Option<String>,
    #[serde(deserialize_with = "required_nullable")]
    pub en: Option<String>,
}
type Check = Result<(), CatalogError>;
fn require(ok: bool, code: IssueCode, context: &str) -> Check {
    if ok {
        Ok(())
    } else {
        Err(CatalogError::format(code, context))
    }
}
fn schema(ok: bool, context: &str) -> Check {
    require(ok, IssueCode::SchemaKeyMismatch, context)
}
pub(crate) fn blank(s: &str) -> bool {
    s.trim().is_empty()
}
pub(crate) fn valid_id(id: &str) -> bool {
    id.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && id.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
}
fn asset_key(s: &str) -> bool {
    let Some((ns, path)) = s.split_once(':') else {
        return false;
    };
    let simple = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_';
    !ns.is_empty()
        && !path.is_empty()
        && ns.bytes().all(simple)
        && path.bytes().all(|b| simple(b) || matches!(b, b'/' | b'-'))
}
impl Source {
    fn validate(&self) -> Check {
        let repo = self.upstream_repo.as_deref().unwrap_or_default();
        let commit = self.upstream_commit.as_deref().unwrap_or_default();
        let reserved_id = self.source_id == "xzonn_pokopia_db";
        let reserved_repo = repo == "Xzonn/PokemonPokopiaDatabase";
        let valid = match self.kind.as_str() {
            "original_sample" | "synthetic_fixture" => !reserved_id && !reserved_repo,
            "upstream_pinned" => {
                !blank(repo)
                    && !blank(commit)
                    && reserved_id == reserved_repo
                    && (!reserved_id || commit == "63e362cb")
            }
            _ => false,
        };
        require(
            valid && valid_id(&self.source_id) && !blank(&self.name) && !blank(&self.license),
            IssueCode::SourceIdentityMismatch,
            "sources",
        )?;
        if reserved_id && self.license != "GPL-3.0-only" {
            return Err(CatalogError::compliance(
                IssueCode::LicenseMismatch,
                "sources.license",
            ));
        }
        Ok(())
    }
}
fn provenance<'a>(
    sources: &BTreeMap<&str, &'a Source>,
    p: &Provenance,
    unknown: &BTreeMap<String, Value>,
) -> Result<&'a Source, CatalogError> {
    let source = *sources.get(p.source_id.as_str()).ok_or_else(|| {
        CatalogError::format(IssueCode::SourceIdentityMismatch, "provenance.source_id")
    })?;
    schema(
        !p.source_record_id.is_empty(),
        "provenance.source_record_id",
    )?;
    if source.license != p.license {
        return Err(CatalogError::compliance(
            IssueCode::LicenseMismatch,
            "provenance.license",
        ));
    }
    // All three static allowlists are empty in 1.0.0. Never echo unknown keys or values.
    if !unknown.is_empty() {
        return Err(CatalogError::compliance(
            IssueCode::UnknownFieldForbidden,
            "unknown_fields",
        ));
    }
    Ok(source)
}
impl Dimensions {
    fn positive(&self) -> bool {
        self.width > 0 && self.height > 0 && self.depth > 0
    }
}
impl Placeable {
    fn geometry(&self) -> Check {
        let d = &self.dimensions;
        schema(
            d.positive()
                && self
                    .building_dimensions
                    .as_ref()
                    .is_none_or(Dimensions::positive),
            "dimensions",
        )?;
        require(
            u64::from(d.width).checked_mul(u64::from(d.depth)) == Some(self.footprint_cells),
            IssueCode::FootprintMismatch,
            &self.id,
        )?;
        let r = &self.rotation;
        let allowed: Option<&[u16]> = match r.mode.as_str() {
            "none" => Some(&[0]),
            "2_way" => Some(&[0, 90]),
            "4_way" => Some(&[0, 90, 180, 270]),
            "unknown" => None,
            _ => {
                return Err(CatalogError::format(
                    IssueCode::RotationModeMismatch,
                    &self.id,
                ));
            }
        };
        require(
            r.allowed_rotations.as_deref() == allowed,
            IssueCode::RotationModeMismatch,
            &self.id,
        )?;
        let turned = Dimensions {
            width: d.depth,
            height: d.height,
            depth: d.width,
        };
        let valid = r.bounds_by_deg.len() == 4
            && ["0", "90", "180", "270"].iter().all(|&angle| {
                let swap = r.mode != "none" && matches!(angle, "90" | "270");
                r.bounds_by_deg.get(angle) == Some(if swap { &turned } else { d })
            });
        require(valid, IssueCode::RotationBoundsMismatch, &self.id)?;
        for parts in [&self.paint_parts, &self.pattern_parts] {
            schema(
                !parts.contains(&0) && parts.windows(2).all(|w| w[0] < w[1]),
                "part slots",
            )?;
        }
        schema(
            matches!(
                self.terrain_class.as_deref(),
                None | Some("natural_terrain" | "building_block" | "liquid")
            ),
            "terrain_class",
        )
    }
    fn permissions(&self, source: &Source) -> Check {
        let ps = &self.placement_support;
        let evidence = match (source.kind.as_str(), self.verification.level.as_str()) {
            ("original_sample", "sample_declared") | ("upstream_pinned", "hardware_l4") => true,
            (_, "unverified" | "upstream_static") => false,
            _ => return Err(CatalogError::format(IssueCode::PermissionMatrix, &self.id)),
        };
        let valid = if ps.auto_build_supported {
            evidence
                && ps.install_type == "ground_standard"
                && ps.unsupported_reason.is_none()
                && self
                    .rotation
                    .allowed_rotations
                    .as_ref()
                    .is_some_and(|a| !a.is_empty())
        } else {
            ps.unsupported_reason.as_deref().is_some_and(|s| !blank(s))
                && matches!(
                    ps.install_type.as_str(),
                    "unknown"
                        | "ground_standard"
                        | "wall_mount"
                        | "ceiling_mount"
                        | "water_surface"
                        | "multi_part_set"
                        | "special_other"
                )
        };
        require(valid, IssueCode::PermissionMatrix, &self.id)
    }
}

impl Catalog {
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, CatalogError> {
        Self::from_json_str(
            std::str::from_utf8(bytes)
                .map_err(|_| CatalogError::format(IssueCode::InvalidJson, "UTF-8"))?,
        )
    }
    pub fn from_json_str(text: &str) -> Result<Self, CatalogError> {
        let raw = json::parse(text).map_err(|code| CatalogError::format(code, "catalog JSON"))?;
        if json::redline(&raw) {
            return Err(CatalogError::compliance(
                IssueCode::RedlineUrlMedia,
                "catalog",
            ));
        }
        // A non-string asset key is a compliance violation, not a serde type error.
        for table in ["items", "placeables"] {
            for row in raw[table].as_array().into_iter().flatten() {
                if row
                    .get("asset_key")
                    .is_some_and(|k| !k.as_str().is_some_and(asset_key))
                {
                    return Err(CatalogError::compliance(IssueCode::AssetKeyInvalid, table));
                }
            }
        }
        let data: CatalogData = serde_json::from_value(raw)
            .map_err(|e| CatalogError::format(IssueCode::SchemaKeyMismatch, e.to_string()))?;
        let mut data = data;
        data.cached_content_digest = None;
        let catalog = Catalog(data);
        catalog.validate()?;
        let digest = crate::digest::digest_catalog(&catalog);
        let mut catalog = catalog;
        catalog.0.cached_content_digest = Some(digest);
        Ok(catalog)
    }
    pub fn placeable(&self, id: &str) -> Option<&Placeable> {
        self.placeables.iter().find(|p| p.id == id)
    }
    pub fn content_digest(&self) -> crate::digest::ContentDigest {
        self.cached_content_digest
            .unwrap_or_else(|| crate::digest::digest_catalog(self))
    }
    pub fn validate(&self) -> Check {
        schema(
            self.schema_version == SCHEMA_VERSION
                && self.geometry_authority == "catalog"
                && valid_id(&self.catalog_id)
                && !blank(&self.catalog_version),
            "catalog header",
        )?;
        let cs = &self.coordinate_system;
        require(
            cs.axes == ["width_x", "height_y", "depth_z"]
                && cs.units == "grid_cell"
                && cs.rotations_deg == [0, 90, 180, 270]
                && cs.rotation_axis == "y_cw",
            IssueCode::CoordinateSystemMismatch,
            "coordinate_system",
        )?;
        let mut sources = BTreeMap::new();
        require(
            !self.sources.is_empty(),
            IssueCode::SourceIdentityMismatch,
            "sources",
        )?;
        for s in &self.sources {
            s.validate()?;
            require(
                sources.insert(s.source_id.as_str(), s).is_none(),
                IssueCode::SourceIdentityMismatch,
                "source_id",
            )?;
        }
        let mut entries = BTreeMap::new();
        let mut official = BTreeSet::new();
        for p in &self.placeables {
            let source = provenance(&sources, &p.provenance, &p.unknown_fields)?;
            p.geometry()?;
            p.permissions(source)?;
        }
        for item in &self.items {
            provenance(&sources, &item.provenance, &item.unknown_fields)?;
        }
        let placeables = self.placeables.iter().map(|p| {
            (
                &p.id,
                &p.official_id,
                &p.names,
                &p.tags,
                &p.recipe_ids,
                &p.acquisition_status,
                false,
            )
        });
        let items = self.items.iter().map(|p| {
            (
                &p.id,
                &p.official_id,
                &p.names,
                &p.tags,
                &p.recipe_ids,
                &p.acquisition_status,
                true,
            )
        });
        for (id, oid, names, tags, recipes, status, item) in placeables.chain(items) {
            schema(!id.is_empty() && !oid.is_empty(), "id")?;
            require(
                entries.insert(id, recipes).is_none() && official.insert(oid),
                IssueCode::CrossTableDuplicateId,
                id,
            )?;
            schema(
                !blank(&names.zh)
                    && !names.ja.as_deref().is_some_and(blank)
                    && !names.en.as_deref().is_some_and(blank),
                "names",
            )?;
            schema(
                tags.iter().all(|t| !blank(t))
                    && tags.iter().collect::<BTreeSet<_>>().len() == tags.len(),
                "tags",
            )?;
            require(
                recipes.iter().all(|r| !blank(r)) && recipes.windows(2).all(|w| w[0] < w[1]),
                IssueCode::RecipeIndexMismatch,
                id,
            )?;
            let valid = if recipes.is_empty() {
                status == "external_or_unmapped" || (item && status == "base_material")
            } else {
                status == "craftable"
            };
            require(valid, IssueCode::AcquisitionRecipeMismatch, id)?;
        }
        let mut ids = BTreeSet::new();
        let mut outputs: BTreeMap<&String, Vec<&String>> = BTreeMap::new();
        for r in &self.recipes {
            schema(
                !r.id.is_empty()
                    && matches!(r.method.as_str(), "craft" | "cook" | "print_3d")
                    && !r.source_recipe_no.as_deref().is_some_and(blank)
                    && r.output_quantity > 0,
                "recipe",
            )?;
            require(
                ids.insert(&r.id) && entries.contains_key(&r.output_item_id),
                IssueCode::RecipeIndexMismatch,
                &r.id,
            )?;
            provenance(&sources, &r.provenance, &r.unknown_fields)?;
            let mut ingredients = BTreeSet::new();
            schema(!r.ingredients.is_empty(), "ingredients")?;
            for ing in &r.ingredients {
                let valid = match (
                    ing.kind.as_str(),
                    &ing.item_id,
                    ing.wildcard_code.as_deref(),
                ) {
                    ("item", Some(id), None) => entries.contains_key(id),
                    ("wildcard_any_ingredient", None, Some("0")) => true,
                    _ => false,
                };
                schema(
                    valid && ing.quantity > 0 && ingredients.insert(&ing.item_id),
                    "ingredient",
                )?;
            }
            outputs.entry(&r.output_item_id).or_default().push(&r.id);
        }
        for (id, index) in entries {
            let mut expected = outputs.remove(id).unwrap_or_default();
            expected.sort_unstable();
            require(
                index.iter().eq(expected),
                IssueCode::RecipeIndexMismatch,
                id,
            )?;
        }
        Ok(())
    }
}
