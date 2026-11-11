# WI-14b day 1: the Retouch lift estimate

Date: 2026-11-11. Lane F, step 27. Base: step 26 on branch `p2-laneF-2026-11-11`.

WI-14 point 4 asks for a day-1 estimate before any lift code. If the estimate exceeds four engineer-days, the ruled fallback ships: Retouch stays off on RAW and version 3 records with the tooltip the item quotes. This ledger records the estimate and the reading behind it.

## What the lift needs, read at the base

| Part | Sites | Work |
|---|---|---|
| A version 3 order in `FrameMap` | `crates/fotella-edit/src/render.rs`, `FrameMap::from_ops`, `to_current`, `to_original`, `unstraighten` | The map runs rotate, crop, straighten. Version 3 runs rotate, straighten, crop. Add an order to the map, so the straighten applies to the turned frame and the crop offset applies in the straightened frame. Write both directions and the size. |
| The map's callers | `render.rs` `render_float_ops`, the tiled paths at the `FrameMap::from_ops` sites, `retouch_status`, `apply_retouch` | Each builds the map from ordered ops. Each must build the version 3 map for a version 3 record. Six sites. |
| The refusals | `version.rs` `refuse_retouch_in_v3` (from `from_ops`, `set`, `set_group`, `migrate_final_crop`), `render.rs` `render_float_v3` and `planned_float_ops`, `sidecar.rs` read and history refusal | Remove the refusal for a version 3 record once the map is right. Keep the sidecar history rule consistent. |
| The UI Retouch tool on version 3 | `crates/fotella-ui/src/gallery.rs` Retouch handlers, `retouch_list`, the heal preview, the `FrameMap::new(&stack, ..)` click map, `edit_screen.rs` panel | Every site reads the version 1 stack (`lb.stack`). Each must read the shown record and land through the record-neutral candidate. |
| Tests | new `v3_retouch_patch_renders_and_persists`, a map round trip for version 3, the oracle against a version 1 render of the same patch on an unstraightened photo | |

## Estimate

| Part | Engineer-days |
|---|---|
| `FrameMap` version 3 order, both directions, with a round-trip test | 0.75 |
| The six map callers and the refusal sites | 0.75 |
| The UI Retouch tool over a version 3 record | 1.25 |
| Acceptance test, oracle, and G0 | 0.75 |
| **Total** | **3.5** |

Both decision notes priced the lift at about 1.5 days. This reading prices it higher, because the UI Retouch tool reads the version 1 stack at every site, and the decision notes did not count that work.

## Ruling

3.5 engineer-days does not exceed four. The lift proceeds, as WI-14 point 4 rules. The fallback does not ship.

This lane pass does not land the lift. The lift is the named remainder of step 27. Until it lands, Retouch on RAW and version 3 records stays off through `op_editable(OpKind::Retouch)`, which asks the engine (step 25). The off control's reason today is the generic "editing is off" hint, not the item's fallback tooltip, because the fallback is not the ruled outcome.
