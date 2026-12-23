# Blueprint schema

Blueprint is a pure JSON description of a grid construction. Coordinates use the
catalog coordinate system (width_x, height_y, depth_z) and half-open boxes. The at
point is the minimum corner of the entity rotated bounding box. Rotation is clockwise
around the y axis and is restricted to 0, 90, 180, or 270 degrees.

fills reference only catalog placeables whose dimensions are 1x1x1; their boxes can
be expanded deterministically into cells, which covers the M1 ground sample. Entities
obtain geometry and adjustable-linking metadata from Catalog; the blueprint never
duplicates linking.adjustable.

Validation is fail-closed: matching catalog entries with auto_build_supported and
hardware_l4 are eligible for hardware automatic building; sample_declared entries are
offline-test only. Catalog-reference mismatch still permits viewing but never permits
automatic building. attach, fine_offset and support_entity_uid are retained as
unverified extensions and disable automatic building.
