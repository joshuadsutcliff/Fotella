# Increment 7 Memory Governor: Independent Verification, Round 3

Date: 2026-10-23

Scope: uncommitted increment 7 work on HEAD `5c2069b`, limited to the revision 3 changes named in the review request. I accepted Hermes's eight-test release run and did not repeat it. I read the metadata lease and writers, acceptance harness, disk refusal, thumbnail decode, lightbox dispatch, and version 1 wrappers. I ran focused failure-path, writer, application, core, and float-reference checks.

## Verdict

The three round 2 defects are closed in their stated scope. Governed compressed PNG XMP cannot inflate without limit, a parent with an inherited role variable fails, and a measured child cannot pass without an RSS figure.

The metadata result has two boundaries. A stable version 2 `CarryFrom` source now keeps its descriptive metadata inside the admitted lease. The version 1 source-profile reader still inflates PNG iCCP without a cap or lease. The 16 MiB XMP policy also refuses a valid PNG packet that the PNG writer could represent.

The Windows change satisfies the safety intent by refusing an unmeasured spill with its own type. Thumbnail source decode and lightbox version 2 export now use the shared governor. Version 1 export remains ungoverned by an explicit policy deferral.

Row 7's `hundred_megapixel_image_stays_within_budget` is **met with caveats**. Its mandatory measured path and strict oracle comparison hold. Evidence remains macOS-only, and the application-wide ceiling is incomplete.

## 1. Metadata Accounting

### Governed version 2 path

`ExportTarget::shape` puts `metadata_lease_bytes` into `ExportShape.metadata_bytes`. `FloatCost::export_stage` adds that value to the streaming scratch, so the planner schedules the metadata and writer at the same time. `export_rows` then takes the metadata lease before `read_source`.

For a `CarryFrom` source of `F` bytes, the initial lease is:

```text
6F
+ 2A, where A = 16,777,217 for a PNG and 0 otherwise
+ 65,537 for the largest framed standard JPEG XMP APP1 segment
+ output-profile writer bytes
+ 1,048,576 parser-state bytes
```

The XMP payload limit is 16,777,216 bytes. `inflate_limited` reads at most 16,777,217, grows its output no further, and refuses when the result is one byte over the limit. The supplied bomb source is 1,326,197 bytes and expands to 1,342,177,280 bytes. Hermes's run proves refusal, partial-file cleanup, settled counters, and a later 2 MiB carry in the same process.

After parsing, `Metadata::heap_bytes` counts the capacities of EXIF, XMP, each IPTC payload, and the outer IPTC vector. `Metadata::write_bytes` adds the live writer copies. The lease grows to that measured value when needed, then shrinks to it.

The JPEG insertion copy is now inside that figure. `write_jpeg_stream` allocates one buffer with exact capacity for:

- one XMP APP1 segment, whose payload is at most 65,504 bytes after the 29-byte header;
- all IPTC APP13 segments, four framing bytes per payload; and
- the output ICC APP2 segments.

The append helpers fill that buffer directly. The `debug_assert_eq!(insert.len(), insert.capacity())` agrees with the size function. The streaming path builds one insertion vector.

For a stable regular file, I found no EXIF, XMP, IPTC, or JPEG insertion buffer outside the version 2 metadata lease. A governed version 2 `CarryFrom` job cannot cross 1,073,741,824 bytes through those buffers because the governor refuses the initial lease or a later growth.

### Remaining metadata routes and limits

`read_png_icc` still uses uncapped `ZlibDecoder::read_to_end`. It is reached by `export_rgba_with_report`, the ungoverned version 1 writer, under both `Strip` and `CarryFrom` because the source profile determines pixel colour. An iCCP stream that expands to 1,073,741,825 bytes exceeds the 1 GiB ceiling through that allocation alone. Its upper bound is the process address space.

The XMP cap refuses a legitimate compressed PNG iTXt packet of 16,777,217 bytes. A PNG output could represent that packet, including its 22 bytes of iTXt keyword and field overhead. The JPEG route loses no packet it could write because its standard XMP payload ceiling is 65,504 bytes. The unqualified PNG `CarryFrom` promise has no 16 MiB exception in the plan, so this is a product-contract limit even though the refusal is typed and leaves no output.

One race remains in the governed path. `metadata_lease_bytes` stats the path, then `read_source` opens and reads it. If the source grows or is replaced after the stat, the read can allocate more than `F` before the post-parse lease growth. The uncharged delta has no fixed bound. Ordinary immutable photo files avoid the race; the code does not enforce that assumption.

The `2F` decoder-internal allowance and the 1,048,576-byte parser allowance remain assumptions. They are identified as estimates in the source. The post-parse `upgrade_to` cannot prove allocations that already happened during parsing. Those allowances remain unproven estimates.

## 2. Harness Failure Paths

### Inherited role variable

Executed:

```text
env FOTELLA_INC7_ROLE=inherited cargo test -p fotella-edit --test increment7_budget hundred_megapixel_image_stays_within_budget -- --exact --nocapture
```

Exit code: 101. Exact panic text:

```text
FOTELLA_INC7_ROLE is set to "inherited" in the parent's environment; unset it, or the acceptance cases would pass without running
```

Cargo reported `FAILED. 0 passed`. This path fails rather than skips.

### Missing `/usr/bin/time`

The machine has `/usr/bin/time`, so I did not execute the missing-tool branch. The branch is a direct assertion before child creation:

```text
<role>: /usr/bin/time is missing, so the child's peak RSS cannot be measured; the RSS assertion is mandatory and the test fails rather than skip it
```

The code path fails. Its live behavior on a machine without the tool is unproven in this review.

### Missing peak figure

I did not replace `/usr/bin/time` or plant a temporary harness change. After a measured child succeeds, `run_child` asserts `rss.is_some()` with:

```text
<role>: no peak RSS in the time output:
<stderr>
```

The code path fails. Its executable result is unproven in this review.

## 3. Windows Disk Ruling

`free_disk_bytes` returns `None` off Unix. The app plans with zero available temporary bytes, then passes a planning error through `disk_refusal`. Only `InsufficientTemporaryDisk` produced from that unknown value becomes `TemporaryDiskUnmeasured { required_bytes }`. Jobs that fit without spill still run.

This satisfies the stated intent. A planned spill job on Windows receives a typed unknown-disk refusal and cannot look like measured zero free space. `cargo test -p fotella-core an_unmeasured_disk_is_its_own_refusal -- --nocapture` passed.

A Windows free-space query is still needed to let large Windows jobs spill. It is a platform capability gap. The typed refusal meets the memory-safety gate for increment 8.

## 4. Application Ceiling, Cheap Half

`ThumbLoader` sends cache misses and every non-cache edge, including the lightbox, through `decode_governed`. That function calls `decode_file_governed`, keeps the returned decode lease, calculates the downscaled RGBA size, calls `lease.upgrade_to` before `thumbnail` allocates the smaller image, then returns the pixels. `cargo test -p fotella-app decodes_lease_from_the_shared_governor -- --nocapture` passed.

Two disclosed limits remain. A cache hit decodes its packed PNG through `from_png` without the governor, with at most 262,144 RGBA bytes at the 256-pixel cache edge. Pixels handed to the gallery outlive the transient decode lease. This change governs source decode pressure. Resident gallery pixels remain outside its scope.

The lightbox keeps an editable `EditStack` only for version 1. A saved version 2 record makes `load` return an error, so the export branch has no open version 1 stack and calls `export_saved`. `SidecarEdits::export_saved` dispatches `StackRecord::V2` to `export_v2`, which decodes, plans, and calls `execute_plan` with the shared governor.

Both focused checks passed:

- `lightbox_export_of_a_version_2_record_exports_the_saved_record` called the saved-record route and never the open-stack route.
- `version_2_records_export_through_the_governed_plan` produced oracle-identical bytes at 1 GiB and 8 MiB. Its peaks were 23,800,000 and 7,195,904 bytes, with settled counters.

An open version 1 stack still calls `SidecarEdits::export`. That route uses ungoverned `decode`, the byte renderer, and `export_rgba_with_metadata`. Comments in `thumbs.rs` and the version dispatch name Josh's pending policy decision. The omission is deliberate.

## 5. Writer and Regression Checks

`streamed_export_carries_metadata_like_the_buffered_writer` passed. It proves the streamed JPEG is byte-identical to the current buffered writer for the same pixels and metadata. For PNG it proves matching non-IDAT chunks and decoded pixels.

The version 1 wrapper behavior is unchanged through the shared helpers:

- ICC still builds the same APP2 bytes and splices them at offset 2.
- IPTC still builds the same APP13 bytes and splices them at offset 2.
- XMP still builds one APP1 segment and splices it at offset 2.
- The buffered call order remains ICC, IPTC, XMP, which yields file order XMP, IPTC, ICC after repeated insertion at offset 2.

`git diff --quiet HEAD -- crates/fotella-edit/tests/goldens crates/fotella-edit/tests/render_version.rs` exited 0.

`cargo test -p fotella-edit --test increment6_float_reference` passed 23 tests with the one documented unreachable case ignored. No float-reference regression appeared.

No temporary defect was placed.

## 6. Final Acceptance Ruling

Row 7 is **met with caveats**. Hermes's release run passed all eight acceptance tests. The RAF governed child peaked at 759,382,016 bytes under the 1,073,741,824-byte budget, while its separate oracle produced a byte-identical 159,404,873-byte file. The oversized metadata case proves the former multi-gigabyte expansion is refused below budget, cleans up, settles the governor, and preserves a valid 2 MiB packet afterward.

The two vacuous-pass routes from round 2 are gone. RSS remains a measured peak from `/usr/bin/time`, with no OS hard limit, and the supplied whole-process evidence is macOS-only. Parser and encoder state still contain named estimates. Those facts support the caveated ruling.

## 7. What Still Blocks Increment 8

1. Decide and apply the version 1 policy. Its full export path remains ungoverned at about 80 B/px, roughly 1.9 GB at 24 MP, and its PNG iCCP read is unbounded. A governed refusal or migration policy closes both concerns.
2. Resolve the colour-managed version 2 input path. `decode_working_file` still creates a contiguous 16 B/px frame, 1,600,000,000 bytes at 100 MP. The app's current governed route assumes sRGB instead of performing a tiled ICC input transform.
3. Ratify the 16 MiB compressed PNG XMP ceiling as product policy or make the limit budget-derived. The current fixed cap refuses a valid 16,777,217-byte PNG packet under `CarryFrom`.
4. Remove the source-size race. The lease must bind the same opened file that is read, or grow before each allocation based on the bytes read.

The harness fixes and the typed Windows refusal do not block increment 8. The cheap application wiring is sound within its stated version 2 and source-decode scope.
