# Auto Color v6 on every path

## Is the render version per-record or per-op?

Per-record. `StackRecord` is `V1(EditStack)` (versions 1 and 4, the `parity` flag
picks the kernels), `V2(FloatStack)` or `V3(FinalCropStack)` (versions 3, 5 and
the legacy 6). The sidecar stores one `render_version` for the whole record. The
render version picks the pipeline (byte or float, straighten before crop) and the
kernels (Bradford for 1 to 3, Picasa parity for 4 and 5) for every op.

Retouch depends on it: only version 1 and 4 (`EditStack`) hold a non-identity
Retouch. `FinalCropStack` (3, 5, 6) refuses it, because `FrameMap` maps patches
in the version 1 and 2 geometry order only. Crop, straighten and the other ops
are per-kind slots in the record and take their kernels from the record version.

## What Auto Color stores

`Op::NeutralBalance(l, m, s)`: three gains. A render reads only these gains and
the record's kernel. It never re-estimates. So the estimator is a property of the
moment the op is made, not of the stored op or of the record: a stored balance
renders byte-identical whatever estimator made it.

## Design

No new op field and no new render version are needed. The op "carries the gains
computed by v6" by being the gains. One constructor,
`fotella_edit::auto_color_balance(rgba, parity, scale)`, makes every new Auto
Color balance, and the three callers use it: the lightbox button
(`Gallery::auto_colour`), I'm Feeling Lucky (`Gallery::lucky`) and batch Auto
Color and batch Lucky (`batch_edit::run_one`).

* It estimates the white with the v6 refinement (`auto_color_v6`, untouched).
* `parity` (record versions 4, 5) returns `auto_color_v6` gains. Otherwise
  (versions 1 to 3, Bradford kernel) the same refined white is turned into
  Bradford gains; where the refinement is skipped that is exactly the old
  `auto_color_sampled(.., false, ..)` result. Cone gains cannot be fed to the
  Bradford kernel, so versions 1 to 3 cannot share the version 4 and 5 numbers;
  they share the white.
* Rounds to four decimals (what a stored balance keeps) and returns `None` when
  nothing needs correcting.

Auto Color never changes the record version. The lightbox no longer starts a
version 6 float record, so a fresh photo stays a version 4 byte record and can
still take Retouch. This removes the regression where Auto Color as first edit
produced a record that could not hold Retouch.

## RenderVersion::V6

Redundant. It renders as version 5 and nothing creates it now. The variant,
`FinalCropStack::empty_v6` and the 6/6 sidecar read and write stay, so a sidecar
written by a development build still loads and renders as before, and the
measurement harness still compiles unchanged. `start_v6` and the lightbox
promotion are removed.

## Compatibility

Old sidecars (no version keys, 1/1 to 5/5, 6/6) read and render byte-identical;
the v3, v4, v5 hash pin test is unchanged. The new behaviour applies only to a
new Auto Color or Lucky press: on a v3, v4 or v5 record it now stores v6-estimated
gains where it used to store Picasa's.

## Open decision: versions 1 to 3 (Bradford kernel)

A record on the Bradford kernel cannot take the version 4 and 5 cone gains and
render the same pixels as a parity record, because the kernel is a property of
the record and a stored balance carries gains only. The constructor therefore
refines the white as version 6 does, then converts it to Bradford gains
(`neutral_balance_from_sample` of the white at G=128, so the white is quantised to
1/128 of a ratio step). That conversion is new and unmeasured. The alternative is
an optional tag on `neutralbalance` (default meaning "legacy") that selects the
parity kernel for that one op inside a version 3 record; it needs a change at the
render call site and was not done. Parity records (versions 4 and 5, the fresh
photo and RAW paths) are unaffected.

## Batch

Batch Auto Color and Lucky read only version 1 and 4 records and skip float
records (version 2, 3, 5, 6) with "render version N"; unchanged by this work.
