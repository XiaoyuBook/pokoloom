use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub const SCHEMA_VERSION: &str = "1.0.0";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogErrorCode {
    Format,
    Compliance,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogError {
    pub code: CatalogErrorCode,
    pub message: String,
}
impl CatalogError {
    fn format(message: impl Into<String>) -> Self {
        Self {
            code: CatalogErrorCode::Format,
            message: message.into(),
        }
    }
    fn compliance(message: impl Into<String>) -> Self {
        Self {
            code: CatalogErrorCode::Compliance,
            message: message.into(),
        }
    }
}
impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}
impl std::error::Error for CatalogError {}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Catalog {
    pub schema_version: String,
    pub catalog_id: String,
    pub catalog_version: String,
    pub coordinate_system: CoordinateSystem,
    pub geometry_authority: String,
    pub items: Vec<Item>,
    pub placeables: Vec<Placeable>,
    pub recipes: Vec<Recipe>,
    #[serde(default)]
    pub sources: Vec<Value>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CoordinateSystem {
    pub axes: Vec<String>,
    pub units: String,
    pub rotations_deg: Vec<u16>,
    pub rotation_axis: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Item {
    pub id: String,
    pub asset_key: String,
    pub acquisition_status: String,
    #[serde(default)]
    pub official_id: Option<String>,
    #[serde(default)]
    pub recipe_ids: Vec<String>,
    #[serde(default)]
    pub provenance: Option<Provenance>,
    #[serde(default)]
    pub unknown_fields: BTreeMap<String, Value>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Placeable {
    pub id: String,
    pub asset_key: String,
    pub acquisition_status: String,
    #[serde(default)]
    pub official_id: Option<String>,
    pub dimensions: Dimensions,
    pub footprint_cells: u64,
    pub rotation: Rotation,
    #[serde(default)]
    pub placement_support: Option<PlacementSupport>,
    #[serde(default)]
    pub linking: Option<Linking>,
    #[serde(default)]
    pub paint_parts: Vec<Value>,
    #[serde(default)]
    pub pattern_parts: Vec<Value>,
    #[serde(default)]
    pub recipe_ids: Vec<String>,
    #[serde(default)]
    pub provenance: Option<Provenance>,
    #[serde(default)]
    pub verification: Option<Verification>,
    #[serde(default)]
    pub unknown_fields: BTreeMap<String, Value>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Dimensions {
    pub width: u64,
    pub height: u64,
    pub depth: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Rotation {
    pub mode: String,
    #[serde(default)]
    pub allowed_rotations: Option<Vec<u16>>,
    pub bounds_by_deg: BTreeMap<String, Dimensions>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlacementSupport {
    pub auto_build_supported: bool,
    #[serde(default)]
    pub install_type: Option<String>,
    #[serde(default)]
    pub unsupported_reason: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Linking {
    pub adjustable: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Verification {
    pub level: String,
    #[serde(default)]
    pub notes: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Provenance {
    pub license: String,
    pub source_id: String,
    #[serde(default)]
    pub source_record_id: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Recipe {
    pub id: String,
    pub method: String,
    pub output_item_id: String,
    pub output_quantity: u64,
    #[serde(default)]
    pub ingredients: Vec<Ingredient>,
    #[serde(default)]
    pub provenance: Option<Provenance>,
    #[serde(default)]
    pub unknown_fields: BTreeMap<String, Value>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Ingredient {
    pub item_id: Option<String>,
    pub kind: String,
    pub quantity: u64,
    #[serde(default)]
    pub wildcard_code: Option<String>,
}

impl Catalog {
    pub fn from_json_str(text: &str) -> Result<Self, CatalogError> {
        reject_duplicate_keys(text.as_bytes())?;
        let raw: Value = serde_json::from_str(text)
            .map_err(|e| CatalogError::format(format!("invalid catalog JSON: {e}")))?;
        validate_shape(&raw)?;
        reject_redlines(&raw)?;
        let catalog: Self = serde_json::from_str(text)
            .map_err(|e| CatalogError::format(format!("invalid catalog JSON: {e}")))?;
        catalog.validate()?;
        Ok(catalog)
    }
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, CatalogError> {
        let text = std::str::from_utf8(bytes)
            .map_err(|_| CatalogError::format("catalog must be UTF-8"))?;
        Self::from_json_str(text)
    }
    pub fn validate(&self) -> Result<(), CatalogError> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(CatalogError::format("schema_version must be 1.0.0"));
        }
        if self.catalog_version.is_empty() {
            return Err(CatalogError::format("catalog_version must not be empty"));
        }
        if self.catalog_id.is_empty()
            || !self.catalog_id.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.')
            })
        {
            return Err(CatalogError::format("invalid catalog_id"));
        }
        if self.sources.is_empty() {
            return Err(CatalogError::format("sources must not be empty"));
        }
        let source_ids: BTreeSet<String> = self
            .sources
            .iter()
            .filter_map(|s| {
                s.get("source_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .collect();
        if source_ids.is_empty() {
            return Err(CatalogError::format("sources require source_id"));
        }
        for source in &self.sources {
            if let Some(kind) = source.get("kind").and_then(Value::as_str) {
                if kind == "upstream_pinned" {
                    let repo = source
                        .get("upstream_repo")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let commit = source
                        .get("upstream_commit")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if repo == "Xzonn/PokemonPokopiaDatabase" && commit != "63e362cb" {
                        return Err(CatalogError::format("unsupported Xzonn upstream_commit"));
                    }
                }
            }
        }
        if self.geometry_authority != "catalog" {
            return Err(CatalogError::format("geometry_authority must be catalog"));
        }
        if self.coordinate_system.axes != ["width_x", "height_y", "depth_z"]
            || self.coordinate_system.units != "grid_cell"
            || self.coordinate_system.rotations_deg != [0, 90, 180, 270]
            || self.coordinate_system.rotation_axis != "y_cw"
        {
            return Err(CatalogError::format(
                "coordinate_system does not match catalog contract",
            ));
        }
        let mut ids = BTreeSet::new();
        let mut official = BTreeSet::new();
        for item in &self.items {
            check_id(&item.id, "item")?;
            check_asset_key(&item.asset_key)?;
            unique(&mut ids, &item.id, "id")?;
            if let Some(v) = &item.official_id {
                unique(&mut official, v, "official_id")?;
            }
            check_unknown(&item.unknown_fields)?;
            check_provenance(item.provenance.as_ref())?;
        }
        for p in &self.placeables {
            check_id(&p.id, "placeable")?;
            check_asset_key(&p.asset_key)?;
            unique(&mut ids, &p.id, "id")?;
            if let Some(v) = &p.official_id {
                unique(&mut official, v, "official_id")?;
            }
            if p.dimensions.width == 0 || p.dimensions.height == 0 || p.dimensions.depth == 0 {
                return Err(CatalogError::format(format!(
                    "placeable {} has non-positive dimensions",
                    p.id
                )));
            }
            let footprint = p
                .dimensions
                .width
                .checked_mul(p.dimensions.depth)
                .ok_or_else(|| CatalogError::format("footprint overflow"))?;
            if p.footprint_cells != footprint {
                return Err(CatalogError::format(format!(
                    "placeable {} footprint_cells mismatch",
                    p.id
                )));
            }
            validate_rotation(p)?;
            check_unknown(&p.unknown_fields)?;
            check_provenance(p.provenance.as_ref())?;
        }
        for recipe in &self.recipes {
            check_id(&recipe.id, "recipe")?;
            unique(&mut ids, &recipe.id, "id")?;
            check_unknown(&recipe.unknown_fields)?;
            check_provenance(recipe.provenance.as_ref())?;
            if recipe.output_quantity == 0 {
                return Err(CatalogError::format(format!(
                    "recipe {} has zero output_quantity",
                    recipe.id
                )));
            }
            if !["craft", "cook", "print_3d"].contains(&recipe.method.as_str()) {
                return Err(CatalogError::format(format!(
                    "recipe {} has invalid method",
                    recipe.id
                )));
            }
            for ingredient in &recipe.ingredients {
                if ingredient.quantity == 0 {
                    return Err(CatalogError::format(format!(
                        "recipe {} has zero ingredient quantity",
                        recipe.id
                    )));
                }
            }
        }
        let item_ids: BTreeSet<_> = self.items.iter().map(|x| x.id.as_str()).collect();
        let placeable_ids: BTreeSet<_> = self.placeables.iter().map(|x| x.id.as_str()).collect();
        let recipe_ids: BTreeSet<_> = self.recipes.iter().map(|x| x.id.as_str()).collect();
        for p in &self.placeables {
            for r in &p.recipe_ids {
                if !recipe_ids.contains(r.as_str()) {
                    return Err(CatalogError::format(format!(
                        "{} references missing recipe {}",
                        p.id, r
                    )));
                }
            }
        }
        for i in &self.items {
            for r in &i.recipe_ids {
                if !recipe_ids.contains(r.as_str()) {
                    return Err(CatalogError::format(format!(
                        "{} references missing recipe {}",
                        i.id, r
                    )));
                }
            }
        }
        for r in &self.recipes {
            if !item_ids.contains(r.output_item_id.as_str())
                && !placeable_ids.contains(r.output_item_id.as_str())
            {
                return Err(CatalogError::format(format!(
                    "recipe {} output missing",
                    r.id
                )));
            }
            for ing in &r.ingredients {
                if let Some(id) = &ing.item_id {
                    if !item_ids.contains(id.as_str()) && !placeable_ids.contains(id.as_str()) {
                        return Err(CatalogError::format(format!(
                            "recipe {} ingredient missing",
                            r.id
                        )));
                    }
                }
            }
        }
        Ok(())
    }
    pub fn placeable(&self, id: &str) -> Option<&Placeable> {
        self.placeables.iter().find(|p| p.id == id)
    }
}

fn check_id(id: &str, kind: &str) -> Result<(), CatalogError> {
    if id.is_empty()
        || !id.bytes().all(|b| {
            b.is_ascii_lowercase()
                || b.is_ascii_digit()
                || b == b'_'
                || b == b'-'
                || b == b'.'
                || b == b':'
        })
    {
        return Err(CatalogError::format(format!("invalid {kind} id")));
    }
    Ok(())
}
fn check_asset_key(value: &str) -> Result<(), CatalogError> {
    let mut split = value.split(':');
    let Some(ns) = split.next() else {
        return Err(CatalogError::compliance("asset_key_invalid"));
    };
    let Some(path) = split.next() else {
        return Err(CatalogError::compliance("asset_key_invalid"));
    };
    if split.next().is_some()
        || ns.is_empty()
        || path.is_empty()
        || !ns
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        || !path.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'/' | b'-')
        })
    {
        return Err(CatalogError::compliance("asset_key_invalid"));
    }
    Ok(())
}
fn unique(set: &mut BTreeSet<String>, value: &str, field: &str) -> Result<(), CatalogError> {
    if !set.insert(value.to_owned()) {
        return Err(CatalogError::format(format!("duplicate {field}: {value}")));
    }
    Ok(())
}
fn check_unknown(fields: &BTreeMap<String, Value>) -> Result<(), CatalogError> {
    if !fields.is_empty() {
        return Err(CatalogError::compliance("unauthorized unknown_fields"));
    }
    Ok(())
}
fn check_provenance(p: Option<&Provenance>) -> Result<(), CatalogError> {
    if let Some(p) = p {
        if p.license.is_empty() || p.source_id.is_empty() {
            return Err(CatalogError::compliance("invalid provenance"));
        }
    }
    Ok(())
}
fn validate_rotation(p: &Placeable) -> Result<(), CatalogError> {
    for deg in [0u16, 90, 180, 270] {
        let Some(d) = p.rotation.bounds_by_deg.get(&deg.to_string()) else {
            return Err(CatalogError::format(format!(
                "{} missing bounds_by_deg",
                p.id
            )));
        };
        let want = if p.rotation.mode == "none" {
            p.dimensions.clone()
        } else if deg == 90 || deg == 270 {
            Dimensions {
                width: p.dimensions.depth,
                height: p.dimensions.height,
                depth: p.dimensions.width,
            }
        } else {
            p.dimensions.clone()
        };
        if *d != want {
            return Err(CatalogError::format(format!(
                "{} bounds_by_deg mismatch",
                p.id
            )));
        }
    }
    if let Some(allowed) = &p.rotation.allowed_rotations {
        if allowed.is_empty()
            || allowed.iter().any(|d| ![0, 90, 180, 270].contains(d))
            || allowed.windows(2).any(|w| w[0] >= w[1])
        {
            return Err(CatalogError::format(format!(
                "{} invalid allowed_rotations",
                p.id
            )));
        }
    }
    let expected: Option<Vec<u16>> = match p.rotation.mode.as_str() {
        "unknown" => None,
        "none" => Some(vec![0]),
        "2_way" => Some(vec![0, 90]),
        "4_way" => Some(vec![0, 90, 180, 270]),
        _ => return Err(CatalogError::format("invalid rotation mode")),
    };
    if p.rotation.allowed_rotations != expected {
        return Err(CatalogError::format(format!(
            "{} rotation allowed_rotations mismatch",
            p.id
        )));
    }
    Ok(())
}

fn validate_shape(raw: &Value) -> Result<(), CatalogError> {
    let Some(root) = raw.as_object() else {
        return Err(CatalogError::format("catalog root must be an object"));
    };
    let allowed = [
        "schema_version",
        "catalog_id",
        "catalog_version",
        "coordinate_system",
        "geometry_authority",
        "items",
        "placeables",
        "recipes",
        "sources",
    ];
    for key in root.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(CatalogError::format(format!(
                "unexpected top-level field: {key}"
            )));
        }
    }
    for (name, fields) in [
        (
            "items",
            &[
                "acquisition_status",
                "asset_key",
                "category",
                "disambiguation",
                "id",
                "names",
                "official_id",
                "provenance",
                "recipe_ids",
                "searchable",
                "tags",
                "unknown_fields",
            ][..],
        ),
        (
            "placeables",
            &[
                "acquisition_status",
                "asset_key",
                "building_dimensions",
                "category",
                "collision_solid",
                "dimensions",
                "disambiguation",
                "footprint_cells",
                "id",
                "linking",
                "names",
                "official_id",
                "paint_parts",
                "pattern_parts",
                "placement_support",
                "provenance",
                "recipe_ids",
                "rotation",
                "searchable",
                "tags",
                "terrain_class",
                "unknown_fields",
                "verification",
            ][..],
        ),
        (
            "recipes",
            &[
                "id",
                "ingredients",
                "method",
                "output_item_id",
                "output_quantity",
                "provenance",
                "source_recipe_no",
                "unknown_fields",
            ][..],
        ),
    ] {
        if let Some(values) = root.get(name).and_then(Value::as_array) {
            for value in values {
                if let Some(obj) = value.as_object() {
                    for key in obj.keys() {
                        if !fields.contains(&key.as_str()) {
                            return Err(CatalogError::format(format!(
                                "unexpected {name} field: {key}"
                            )));
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

fn reject_redlines(value: &Value) -> Result<(), CatalogError> {
    match value {
        Value::String(s) => {
            let lower = s.to_ascii_lowercase();
            if lower.contains("http://")
                || lower.contains("https://")
                || [
                    ".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".svg", ".ico", ".glb",
                    ".gltf", ".obj", ".fbx", ".dae", ".mp4", ".webm", ".wav", ".mp3", ".ogg",
                ]
                .iter()
                .any(|suffix| lower.ends_with(suffix))
            {
                return Err(CatalogError::compliance(
                    "URL or media reference is forbidden",
                ));
            }
        }
        Value::Array(values) => {
            for item in values {
                reject_redlines(item)?
            }
        }
        Value::Object(values) => {
            for (key, item) in values {
                if key.to_ascii_lowercase().contains("url")
                    || key.to_ascii_lowercase().contains("image")
                {
                    return Err(CatalogError::compliance(
                        "URL or media reference is forbidden",
                    ));
                }
                reject_redlines(item)?
            }
        }
        _ => {}
    }
    Ok(())
}

// serde_json otherwise keeps the last value for duplicate keys; catalog parsing is strict.
fn reject_duplicate_keys(bytes: &[u8]) -> Result<(), CatalogError> {
    let mut i = 0;
    scan_value(bytes, &mut i)?;
    skip_ws(bytes, &mut i);
    if i != bytes.len() {
        return Err(CatalogError::format("trailing JSON data"));
    }
    Ok(())
}
fn skip_ws(b: &[u8], i: &mut usize) {
    while *i < b.len() && b" \t\r\n".contains(&b[*i]) {
        *i += 1;
    }
}
fn scan_string(b: &[u8], i: &mut usize) -> Result<String, CatalogError> {
    let start = *i;
    if b.get(*i) != Some(&b'"') {
        return Err(CatalogError::format("expected JSON string"));
    }
    *i += 1;
    let mut escaped = false;
    while *i < b.len() {
        let c = b[*i];
        *i += 1;
        if escaped {
            escaped = false;
            continue;
        }
        if c == b'\\' {
            escaped = true;
        } else if c == b'"' {
            let s = std::str::from_utf8(&b[start..*i])
                .map_err(|_| CatalogError::format("invalid UTF-8"))?;
            return serde_json::from_str(s)
                .map_err(|e| CatalogError::format(format!("invalid string: {e}")));
        }
    }
    Err(CatalogError::format("unterminated JSON string"))
}
fn scan_value(b: &[u8], i: &mut usize) -> Result<(), CatalogError> {
    skip_ws(b, i);
    match b.get(*i) {
        Some(b'{') => {
            *i += 1;
            skip_ws(b, i);
            let mut keys = BTreeSet::new();
            if b.get(*i) == Some(&b'}') {
                *i += 1;
                return Ok(());
            }
            loop {
                skip_ws(b, i);
                let k = scan_string(b, i)?;
                if !keys.insert(k) {
                    return Err(CatalogError::format("duplicate JSON object key"));
                }
                skip_ws(b, i);
                if b.get(*i) != Some(&b':') {
                    return Err(CatalogError::format("expected colon"));
                }
                *i += 1;
                scan_value(b, i)?;
                skip_ws(b, i);
                match b.get(*i) {
                    Some(b',') => *i += 1,
                    Some(b'}') => {
                        *i += 1;
                        break;
                    }
                    _ => return Err(CatalogError::format("expected comma or object end")),
                }
            }
            Ok(())
        }
        Some(b'[') => {
            *i += 1;
            skip_ws(b, i);
            if b.get(*i) == Some(&b']') {
                *i += 1;
                return Ok(());
            }
            loop {
                scan_value(b, i)?;
                skip_ws(b, i);
                match b.get(*i) {
                    Some(b',') => *i += 1,
                    Some(b']') => {
                        *i += 1;
                        break;
                    }
                    _ => return Err(CatalogError::format("expected comma or array end")),
                }
            }
            Ok(())
        }
        Some(b'"') => scan_string(b, i).map(|_| ()),
        Some(_) => {
            let start = *i;
            while *i < b.len() && !b" \t\r\n,]}".contains(&b[*i]) {
                *i += 1;
            }
            if *i == start {
                Err(CatalogError::format("invalid JSON value"))
            } else {
                Ok(())
            }
        }
        None => Err(CatalogError::format("unexpected end of JSON")),
    }
}
