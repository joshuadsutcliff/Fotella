# Canon body coverage and Lightroom-parity scope

Date: 2026-11-04

## Requirement

Josh's requirement is coverage for any and all Canon camera bodies, together with the mainstream file types and variations that Adobe Lightroom supports. The earlier question about one Canon body is withdrawn. A successful reservation for one card or one camera cannot satisfy this requirement.

This is a measured scope. It distinguishes four separate gates:

1. Fotella must recognise and route the container.
2. The isolated RAW decoder must know the camera body.
3. A measured memory reservation must admit the worker's decoded geometry and source size.
4. The decoder must return a frame that satisfies Fotella's frame contract.

A body works only when all four gates pass. A cap by itself does not establish body support.

## Authorities and counting method

The plan of record is `2026-11-03-Format-Support-Plan.md` in the Fotella project vault. Its sibling evidence was rechecked against PhotoCraft at `2df9f80` and LightCraft at `5a09d07`. Adobe's current [Lightroom supported image formats](https://helpx.adobe.com/lightroom-classic/help/supported-file-formats.html), [supported camera table](https://helpx.adobe.com/camera-raw/desktop/dng-and-file-formats/camera-raw-plug-supported-cameras.html), and [video format table](https://helpx.adobe.com/lightroom-classic/desktop/kb/video-support-lightroom.html) are the second authority.

The decoder facts come from pinned `rawler 0.8.0`, especially `src/decoders/mod.rs` and `data/cameras/canon/*.toml` in the installed crate source. The Canon table count was produced by parsing every top-level Canon TOML file with Python's `tomllib`, then counting distinct non-empty `clean_model` values. There are 142 profile files and 140 distinct Canon body names. `PowerShot G7 X` and `PowerShot S100` each have two profiles, so counting files would overstate the body count by two.

## Canon containers and geometry

Canon's current [Digital Photo Professional documentation](https://cam.start.canon/tc/S002/manual/html/UG-00_Before_0060.html) lists `.CRW`, `.CR2`, `.CR3`, and legacy `.TIF` among Canon RAW images. Adobe's Canon table confirms that the original EOS-1D and EOS-1Ds use `.TIF`; those files collide with the ordinary TIFF extension. Canon also documents `.CIP` and `.CRN`, but this lane did not establish either as a camera-recorded container. They remain outside the camera-body claim.

| Camera RAW container | Largest Canon body established in this lane | Published image geometry | Reservation-relevant result |
|---|---|---:|---|
| CRW | PowerShot Pro1 | 3264 x 2448 = 7,990,272 published output pixels; the worker reports 3344 x 2484 = 8,306,496 raw-frame pixels | Real Pro1 and EOS D60 files were measured. The CRW pixel cap is 8,306,496 and the source cap is 8,591,234 bytes. The Pro1 is the largest camera-recorded CRW body found in Canon and Adobe support material. |
| CR2 | EOS 5DS and EOS 5DS R | 8688 x 5792 = 50,320,896 pixels | CR2 uses a guarded per-pixel formula and has no measured pixel cap. Its reservation therefore admits this geometry by extrapolation. Both bodies are present in rawler's Canon table. |
| CR3 | EOS R5 Mark II | 8192 x 5464 = 44,761,088 published output pixels; the worker reports 8480 x 5650 = 47,912,000 raw-frame pixels | The measured CR3 cap is 47,912,000 pixels, exactly the largest worker geometry observed for this body. No Canon CR3 body in the pinned decoder table exceeds it. |
| Canon RAW TIF | EOS-1Ds | 4064 x 2704 = 10,989,056 pixels | Unclosed. Fotella routes `.tif` through its raster TIFF contract, while Adobe identifies EOS-1D and EOS-1Ds `.TIF` files as camera RAW. No RAW reservation or content-based route exists for this collision. |

The EOS 5DS and 5DS R figure comes from Canon's [official specifications](https://asia.canon/en/support/6200276100). The R5 Mark II figure comes from Canon's [official product specification](https://sfcc-service.canon-europe.com/6536C006/6536C006.html) and the committed worker measurements. The PowerShot Pro1 figure and its CRW output are recorded by Adobe's Canon camera table and the camera's published 3264 x 2448 RAW specification. Adobe's table supplies the EOS-1Ds TIF container; Canon's [EOS-1Ds specification](https://global.canon/en/c-museum/product/dslr782.html) gives the 4064 x 2704 RAW size.

The CR3 conclusion is scoped to the pinned table. It is not a claim about a Canon body that rawler does not know. The current Adobe table includes newer bodies absent from rawler, so a future table update requires a new geometry comparison and fresh measurements where a bound changes.

## Canon bodies known to the decoder

Pinned rawler holds 140 distinct Canon `clean_model` values in 142 profile files. That count is a hard upper bound on body-specific decode. `rawler` returns an unknown-camera error for a body absent from the table. A reservation cannot admit such a body because the worker never reaches a valid probe record.

Notable Adobe-supported Canon bodies absent from this rawler table include EOS R1, EOS Ra, EOS R6 V, EOS R8 Mark II, EOS-1D C, EOS 20Da, EOS 60Da, PowerShot 600, PowerShot A5, PowerShot A50, PowerShot Pro70, and PowerShot Pro90 IS. This list demonstrates the bound and is not an exhaustive diff of every regional alias. Each missing body needs a decoder table that knows the body's model string and sensor parameters. Raising a Fotella reservation cannot help it.

The table does contain EOS 5DS, EOS 5DS R, EOS R5 Mark II, PowerShot Pro1, EOS D60, and the other Canon bodies used for this lane's geometry and sample checks.

## RAW reservation coverage

Rawler advertises 29 filename extensions:

`ARI ARW CR2 CR3 CRM CRW DCR DCS DNG ERF IIQ KDC MEF MOS MRW NEF NRW ORF ORI PEF RAF RAW RW2 RWL SRW 3FR FFF X3F QTK`

Fotella has measured fixed keys for ARW, CR3, NEF, ORF, PEF, and RW2. CR2, DNG, and RAF use the earlier guarded measured formulas. This lane adds a measured CRW identity instead of allowing rawler's CRW hint to collapse to `Unknown`.

Rawler normalises several extensions to a shared decoder identity. CRM uses CR3, ORI uses ORF, RWL uses DNG, and 3FR or FFF use TFR. The adapter still maps these rawler identities to `Unknown`: ARI, DCR, DCS, ERF, IIQ, KDC, MEF, MOS, MRW, NRW, QTK, SRW, TFR, and X3F. Those identities remain refused because they have no five-run evidence and no reservation key. The Fotella admission list also omits rawler-supported ARI, CRM, DCS, ORI, and QTK. Adding an extension without its reservation would only move the refusal later in the path.

The remaining identities were not closed with a token sample. Each needs representative bodies and variations, lawful provenance, five successful runs per file, then a body-range check before a cap can be claimed. Adobe's table also documents compressed MOS and IIQ exclusions, so those variations need separate decoder evidence rather than a broad container claim.

## Lightroom-parity diff

| Lightroom surface | Variations Adobe documents | Fotella tier on 2026-11-04 | Gap |
|---|---|---|---|
| Camera RAW | Camera-specific proprietary RAW, including Canon CRW, CR2, CR3 and legacy TIF | RAW worker for recognised extensions, bounded by body table and reservation | Unknown bodies, Canon RAW TIF routing, 14 unmeasured rawler identities, and five rawler extensions absent from admission. |
| DNG | Camera DNG and 32-bit DNG | Decoded; CFA U16 and F32 have formulas, three-channel linear DNG has a 34,822,636-pixel cap | Three-channel DNG above the measured cap is deliberately refused. Other F32 operating points remain provisional. |
| JPEG and JPEG XL | JPEG/JFIF, JPEG XL | JPEG/JFIF decode; JXL recognition only | No JXL decoder. |
| TIFF | 8-bit, 16-bit, and 32-bit; up to 65,000 pixels per side and 512 MP | 8-bit and 16-bit TIFF decode at native integer depth | Floating-point TIFF is explicitly refused. The Lightroom size envelope is not proved by Fotella fixtures. Canon RAW TIF is misrouted as raster TIFF. |
| PNG | RGB, indexed, grayscale, bitmap, and supported alpha variations | Decoded through the still contract | The exact Lightroom variation matrix is not pinned by Fotella's tests. No parity claim beyond the tested decoder contract. |
| WebP | Lossy, lossless, transparency | Decoded | No known extension gap. |
| AVIF | SDR and HDR editing | Recognition only | No AVIF decoder in the tree. |
| HEIF/HEIC/HIF | HEIF, `.heic`, and `.HIF`, with OS-dependent support | HEIC and HEIF recognition only; HIF absent | HIF admission gap and no cleared decoder. Fotella's licence gate leaves `heic-rs` unverified and records LGPL provenance concerns for other HEVC routes. |
| PSD | 8-bit and 16-bit PSD with Maximize Compatibility; 32-bit should be saved as TIFF or PSB | Recognition-only placeholder with explicit refusal | Deliberate decoder exclusion. |
| PSB | Maximize Compatibility, long edge up to 65,000 pixels, maximum 512 MP; desktop and newer Android read support | Recognition-only placeholder | Deliberate decoder exclusion. |
| CMYK inputs | Imported, with Lightroom adjustments and output in RGB | No explicit Fotella CMYK contract or fixture | Variation parity is unproved and remains closed. |
| Video | AVI, MP4, MOV, AVCHD; extensions MOV, M4V, MP4, MPE, MPG, AVI, MTS, 3GP, 3GPP, M2T, M2TS, subject to installed codecs | Recognition only for 12 extensions; no video decoder | MPE, 3GPP, and M2T are absent. Every video remains undecoded. `fotella-video` contains the frame contract and capture seam only. |

PhotoCraft and LightCraft remain useful implementation evidence. They confirm recognition and decoder options, including a pure-Rust HEIF experiment in the siblings. Adobe defines the parity target because it names the camera bodies, file variants, platform conditions, and size limits that the sibling extension lists omit.

## Barriers and deliberate exclusions

### Licence or distribution clearance

HEIF, HEIC, and HIF have no cleared Fotella decoder. `docs/licence-gates.md` marks the candidate `heic-rs` licence and borrowed provenance as unverified, and records LGPL concerns around other HEIF implementations. LightCraft also treats HEVC patents as a distributor decision. This is an uncleared licence and distribution gate plus a missing linked decoder. The earlier claim that Fotella already links an LGPL-3.0 HEIF library is false: no HEIF decoder is present in `Cargo.lock`.

`rawler` is LGPL-2.1 and is deliberately confined to the separately shipped RAW worker. That licence boundary is already accepted and is not the reason an individual RAW identity remains closed.

### Missing decoder or missing decoder knowledge

AVIF and JPEG XL have no decoder in Fotella. Video has no decoder. Canon bodies absent from rawler need a new decoder table. The unmeasured rawler identities need representative measurements before Fotella can reserve them. Floating-point TIFF needs a fixture-backed interpretation of transfer and samples before the current refusal can move.

### Deliberate exclusion

PSD and PSB are recognition-only editing-project placeholders. Video is catalogued for later phases while decode and playback remain outside the current crate. Compressed MOS and IIQ cannot inherit a claim from uncompressed samples. Three-channel DNG above its measured cap remains closed.

## Sample provenance

| File | Purpose | Source | Licence and handling |
|---|---|---|---|
| `Canon-EOS-D60.CRW` | CRW reservation point | [RevelRaw sample release](https://github.com/tellodaniel/revelraw-sample-raw-files/releases/download/v1/Canon-EOS-D60.CRW), copied byte-for-byte from raw.pixls.us sample 2010 | CC0 1.0 Universal. Not committed. |
| `RAW_CANON_PRO1_ARGB.CRW` | Largest established CRW body and reservation cap | [raw.pixls.us Canon PowerShot Pro1](https://raw.pixls.us/data/Canon/PowerShot%20Pro1/RAW_CANON_PRO1_ARGB.CRW) | The archive does not publish cleared CC0 evidence for this legacy file. Used locally for measurement only and not redistributed. |
| Existing rows in `results.tsv` | ARW, CR3, NEF, ORF, PEF, and RW2 reservations | Per-file `#source` lines in the ledger | CC0 1.0 as recorded beside each URL. |

The committed `results.tsv` holds file digests and the five-run measurements. The samples themselves remain outside the repository.

## What this lane closes

CRW gains its own identity, wire value, five-run reservation evidence, and a 107,701,863-byte managed reservation. The legacy Pro1 sample exposed rawler 0.8.0's invalid white-balance sentinel; the adapter converts only that observed sentinel, plus the all-zero missing value, to Fotella's established all-NaN missing-WB representation. Other malformed partial white balances remain refused.

The CR2, CR3, and CRW geometry conclusions are explicit. CR2 has no pixel cap. CR3 covers the largest known rawler geometry at 47,912,000 pixels. CRW's 8,306,496-pixel cap comes from the largest real camera-recorded CRW sample this lane could measure. Its 8,591,234-byte source cap is the largest of the two measured files, so unmeasured compression and preview variations above that size remain refused.

Full Canon coverage remains unachieved because the decoder table omits Canon bodies and Canon RAW TIF is misrouted. Lightroom file parity also remains unachieved for the decoder, variation, and licence reasons above. The scope records those residuals without turning recognition into a decode claim.
