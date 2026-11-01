# QoL correction pass

1. `docs/2026-10-26-desktop-quality-of-life-spec.md`: says Hermes's fifteen-row count was wrong and the council corrected candidate statuses row by row across the table, without an ID total.
2. The spec, layout spec, TODO, and vault decision note: say the script report marks Crop and Straighten unavailable while the interface shows them enabled, and the report needs correction.
3. The spec, TODO, and vault decision note: say Escape with a photo open leaves the menu open because the photo-open arm runs first and close does not clear menu state; check the menu before closing the photo.
4. `docs/2026-10-26-desktop-quality-of-life-spec.md`: marks F5 PARTIAL and removes it from the shipped list because failures are stated in words and offer no action.
5. The spec and TODO: say the thumbnail is dropped when leaving the photo and rendered thumbnails are never cached; B8 remains PARTIAL.
6. `docs/2026-10-17-legacy-ui-layout-spec.md`: says controls with an engine are enabled and controls whose engine is not built render disabled.
