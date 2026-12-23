use loom_core::{Blueprint, CapabilityLevel, Catalog, GridBox, Point};

#[test]
fn catalog_sample_is_accepted() {
    let text = include_str!("../../../tools/catalog/samples/catalog.sample.json");
    let catalog = Catalog::from_json_str(text).expect("catalog sample should satisfy the contract");
    assert_eq!(catalog.schema_version, "1.0.0");
    assert!(catalog.placeable("blk_brick").is_some());
}

#[test]
fn duplicate_json_keys_are_rejected() {
    let err = Catalog::from_json_str(r#"{"schema_version":"1.0.0","schema_version":"1.0.0"}"#)
        .unwrap_err();
    assert!(err.message.contains("duplicate"));
}

#[test]
fn half_open_boxes_allow_edge_touching() {
    let catalog = Catalog::from_json_str(include_str!(
        "../../../tools/catalog/samples/catalog.sample.json"
    ))
    .unwrap();
    let blueprint = Blueprint {
        schema_version: "1.0.0".into(),
        catalog_ref: loom_core::blueprint::CatalogRef {
            catalog_id: catalog.catalog_id.clone(),
            catalog_version: catalog.catalog_version.clone(),
        },
        bounds: GridBox {
            origin: Point {
                width_x: 0,
                height_y: 0,
                depth_z: 0,
            },
            size: loom_core::blueprint::Dimensions {
                width_x: 2,
                height_y: 1,
                depth_z: 1,
            },
        },
        anchor: None,
        fills: vec![
            loom_core::blueprint::Fill {
                placeable_id: "blk_brick".into(),
                bounds: GridBox {
                    origin: Point {
                        width_x: 0,
                        height_y: 0,
                        depth_z: 0,
                    },
                    size: loom_core::blueprint::Dimensions {
                        width_x: 1,
                        height_y: 1,
                        depth_z: 1,
                    },
                },
                rotation_deg: 0,
                paint: vec![],
            },
            loom_core::blueprint::Fill {
                placeable_id: "blk_brick".into(),
                bounds: GridBox {
                    origin: Point {
                        width_x: 1,
                        height_y: 0,
                        depth_z: 0,
                    },
                    size: loom_core::blueprint::Dimensions {
                        width_x: 1,
                        height_y: 1,
                        depth_z: 1,
                    },
                },
                rotation_deg: 0,
                paint: vec![],
            },
        ],
        entities: vec![],
        zones: vec![],
    };
    let capabilities = blueprint.validate(&catalog).unwrap();
    assert_eq!(capabilities[0].level, CapabilityLevel::OfflineTest);
}

#[test]
fn catalog_mismatch_is_not_automatic() {
    let catalog = Catalog::from_json_str(include_str!(
        "../../../tools/catalog/samples/catalog.sample.json"
    ))
    .unwrap();
    let mut blueprint = Blueprint {
        schema_version: "1.0.0".into(),
        catalog_ref: loom_core::blueprint::CatalogRef {
            catalog_id: "other".into(),
            catalog_version: "1.0.0".into(),
        },
        bounds: GridBox {
            origin: Point {
                width_x: 0,
                height_y: 0,
                depth_z: 0,
            },
            size: loom_core::blueprint::Dimensions {
                width_x: 1,
                height_y: 1,
                depth_z: 1,
            },
        },
        anchor: None,
        fills: vec![loom_core::blueprint::Fill {
            placeable_id: "blk_brick".into(),
            bounds: GridBox {
                origin: Point {
                    width_x: 0,
                    height_y: 0,
                    depth_z: 0,
                },
                size: loom_core::blueprint::Dimensions {
                    width_x: 1,
                    height_y: 1,
                    depth_z: 1,
                },
            },
            rotation_deg: 0,
            paint: vec![],
        }],
        entities: vec![],
        zones: vec![],
    };
    assert_eq!(
        blueprint.validate(&catalog).unwrap()[0].level,
        CapabilityLevel::NotAutomatic
    );
    blueprint.catalog_ref.catalog_id = catalog.catalog_id.clone();
    assert!(blueprint.validate(&catalog).is_ok());
}
