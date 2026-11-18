//! Render versions and the versioned stack record.
//!
//! A saved edit is only a description. The same description rendered by two
//! different pipelines gives two different photos, so every stack record carries
//! the render semantics it was made under, and the reader refuses to guess.
//!
//! # Two kinds of version
//!
//! * `schema_version` is the grammar of the edit section: which keys exist and
//!   how their values are spelled.
//! * `render_version` is the render semantics of the whole stack: which kernels
//!   and which pipeline turn the record into pixels.
//!
//! The two are distinct in meaning and coupled in storage: `read_version` accepts
//! only matched pairs, and [`StackRecord::schema_version`] returns the render
//! number. The grammar of the undo and redo sections is carried by neither. It
//! has its own marker, `journal_version` (see the `sidecar` module), which moves
//! alone.
//!
//! Op-level versions such as [`RETOUCH_RENDER_VERSION`](crate::op::RETOUCH_RENDER_VERSION)
//! cover only the record grammar of that one op. They do not replace the stack
//! render version.
//!
//! The two stored keys are [`SCHEMA_VERSION_KEY`] and [`RENDER_VERSION_KEY`],
//! both inside the `[fotella.edit:<file>]` section. Missing keys mean version 1,
//! so every sidecar written before the gate existed is a v1 record. Readers
//! never reinterpret a v1 record through the float kernels, and an unknown
//! version is a loud error, never a default.
//!
//! # The version lives in the type
//!
//! [`EditStack`] is the v1 byte-render record and is unchanged. [`FloatStack`]
//! is the v2 float record. [`StackRecord`] is the stored version field lifted
//! into the type system: the variant is the version. `FloatStack` deliberately
//! never exposes an `EditStack` (no deref, no accessor, no conversion), so a v2
//! record cannot be handed to the byte kernels by accident.
//!
//! # The RAW develop recipe
//!
//! A [`FloatStack`] may also carry a [`RawDevelopRecipe`]: every decision the
//! RAW develop made (levels, white balance, camera matrix, demosaic,
//! orientation), so a re-opened photo develops bit-identically. The recipe keys
//! (`raw.<field>`, see the `sidecar` module) are an additive optional part of
//! schema 2 with no version bump: no v2 record has shipped yet and v2's grammar
//! is still being defined, so there is no stored record to protect. The dispatch
//! rules in `read_version` do not read them (absent/absent, 1/1, 2/2, 3/3). A v1
//! record never carries a recipe.
//!
//! # THE BUMP RULE
//!
//! This is for a future author who has not read the plan. A kernel or pipeline
//! change needs a new render version when all three of these hold:
//!
//! 1. The same source bytes and a valid saved Fotella stack can reach the
//!    changed code.
//! 2. The canonical CPU full-resolution output differs in any pixel, or in any
//!    covered output metadata.
//! 3. The difference comes from decode, camera data, input transform, op order,
//!    math, interpolation, alpha handling, output transform, rounding, or a
//!    changed default.
//!
//! The golden corpus decides. The v1 goldens under
//! `tests/goldens/render_v1/` are frozen. If any golden of a prior version
//! changes, either restore the old path, or add a new render version and keep
//! the old path alive. Never re-bless a frozen golden.
//!
//! No bump is needed for UI layout, caches, scheduling, faster code that is
//! byte-exact with the old code, a GPU preview while the canonical CPU output
//! stays fixed, or a new op that old stacks cannot contain. (A change to the
//! edit section's grammar may need a `schema_version` move even when the render
//! version stays put. A change to journal entries moves `journal_version` alone.)
//!
//! Bug fixes follow the same rule. A fix that changes pixels of saved stacks is
//! a new render version. A security defect makes the old version a loud
//! unsupported error plus an explicit migration, never silent new pixels.

use crate::error::{EditError, Result};
use crate::op::{CropRect, Op, OpKind, Rotate};
use crate::record::{Applied, EditStack, ExportMetadata, JournalEntry};
use fotella_image::RawDevelopRecipe;

/// The sidecar key holding the record grammar version.
pub const SCHEMA_VERSION_KEY: &str = "schema_version";

/// The sidecar key holding the render semantics version.
pub const RENDER_VERSION_KEY: &str = "render_version";

/// Which render semantics a stack record belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderVersion {
    /// The frozen gamma-byte kernels. What every sidecar without version keys
    /// means.
    V1 = 1,
    /// The linear float core. Only the ops ported to float can render.
    V2 = 2,
    /// Linear float with straighten before the migrated final crop.
    V3 = 3,
    /// The version 1 byte pipeline (geometry, op order, Retouch, every op)
    /// with the Picasa-parity kernels: the classic parity twin. Fresh edits on
    /// an empty stack start here. It rides in [`StackRecord::V1`] as an
    /// [`EditStack`] whose `parity` flag is set.
    V4 = 4,
    /// Version 3's pipeline (straighten before the final crop, no Retouch)
    /// with the Picasa-parity kernels: the final-crop parity twin. A version 4
    /// stack becomes version 5 when straighten and crop combine.
    V5 = 5,
    /// Version 5's pipeline and kernels with the refined Auto Color white
    /// ([`fotella_image::auto_color_v6`]). A new Auto Color edit on a photo with
    /// no other edit starts here. It renders exactly as version 5 does; the
    /// version says how its stored balance was estimated, and keeps a version
    /// 3, 4 or 5 record from ever taking the new estimator by accident.
    V6 = 6,
}

/// Refuse a non-identity Retouch for a v3 or v5 record, which cannot render one. An
/// identity Retouch draws nothing and stands for a cleared slot, so it passes.
pub(crate) fn refuse_retouch_in_v3(op: &Op) -> Result<()> {
    refuse_retouch(op, RenderVersion::V3)
}

/// [`refuse_retouch_in_v3`] naming `version`, which is v3 or its parity twin v5.
pub(crate) fn refuse_retouch(op: &Op, version: RenderVersion) -> Result<()> {
    if matches!(op, Op::Retouch(_)) && !op.is_identity() {
        return Err(EditError::NotInRenderVersion {
            op: OpKind::Retouch.key(),
            version: version.as_u32(),
        });
    }
    Ok(())
}

/// A float record whose crop is expressed in the straightened frame: render
/// version 3, or version 5, which runs the same pipeline with the Picasa-parity
/// kernels. Both ride in [`StackRecord::V3`]; [`FinalCropStack::render_version`]
/// says which. A stack built by [`FinalCropStack::from_ops`] or `default` is v3;
/// the sidecar reader keeps the version it finds, and promoting a version 4
/// stack makes version 5. Neither holds a non-identity Retouch: `FrameMap` maps
/// patches in the version 1 and 2 geometry order only, so the refusal is about
/// geometry, not just op order.
#[derive(Debug, Clone, PartialEq)]
pub struct FinalCropStack {
    inner: FloatStack,
    version: RenderVersion,
}

impl Default for FinalCropStack {
    fn default() -> Self {
        Self {
            inner: FloatStack::default(),
            version: RenderVersion::V3,
        }
    }
}

impl FinalCropStack {
    /// An empty version 6 record: version 5's geometry and kernels, where a
    /// new Auto Color edit starts. See [`RenderVersion::V6`].
    pub fn empty_v6() -> Self {
        Self::default().with_version(RenderVersion::V6)
    }

    /// An empty version 5 record: the final-crop geometry with the parity
    /// kernels. This is where a photo with no edits starts (a RAW photo, whose
    /// edits cannot run on the version 1 byte renderer), the way an empty
    /// version 1 stack starts at version 4.
    pub fn empty_parity() -> Self {
        Self::default().with_version(RenderVersion::V5)
    }

    /// This record as a version 6 start, when it is an untouched version 5
    /// record (no op, no undo or redo history, a readable history; a RAW develop
    /// recipe is kept). Nothing saved changes pixels, since nothing is saved.
    /// `None` for any other record.
    pub fn start_v6(&self) -> Option<Self> {
        (self.version == RenderVersion::V5
            && self.is_empty()
            && self.journal_is_empty()
            && self.redo_is_empty()
            && self.history_refusal().is_none())
        .then(|| self.clone().with_version(RenderVersion::V6))
    }

    /// Whether the record holds nothing: no op, no undo or redo history, no
    /// RAW develop recipe, and a readable history.
    pub fn holds_nothing(&self) -> bool {
        self.is_empty()
            && self.journal_is_empty()
            && self.redo_is_empty()
            && self.history_refusal().is_none()
            && self.raw_develop().is_none()
    }

    /// Build from ops. A non-identity Retouch is
    /// [`EditError::NotInRenderVersion`], since this record cannot render it.
    pub fn from_ops<I: IntoIterator<Item = Op>>(ops: I) -> Result<Self> {
        let ops: Vec<Op> = ops.into_iter().collect();
        ops.iter().try_for_each(refuse_retouch_in_v3)?;
        Ok(Self {
            inner: FloatStack::from_ops(ops)?,
            version: RenderVersion::V3,
        })
    }

    pub fn ops(&self) -> Vec<Op> {
        self.inner.ops()
    }

    pub fn get(&self, kind: OpKind) -> Option<Op> {
        self.inner.get(kind)
    }

    /// Set an op, recording the change for undo. A non-identity Retouch is
    /// [`EditError::NotInRenderVersion`] and the stack is unchanged.
    pub fn set(&mut self, op: Op) -> Result<Applied> {
        refuse_retouch(&op, self.version)?;
        self.inner.set(op)
    }

    /// Set several ops as one undo step. See [`EditStack::set_group`]. A
    /// non-identity Retouch among them is [`EditError::NotInRenderVersion`] and
    /// the stack is unchanged.
    pub fn set_group<I: IntoIterator<Item = Op>>(
        &mut self,
        ops: I,
    ) -> Result<Option<JournalEntry>> {
        let ops: Vec<Op> = ops.into_iter().collect();
        ops.iter()
            .try_for_each(|op| refuse_retouch(op, self.version))?;
        self.inner.set_group(ops)
    }

    pub fn undo(&mut self) -> Result<Option<JournalEntry>> {
        self.inner.undo()
    }

    pub fn redo(&mut self) -> Result<Option<JournalEntry>> {
        self.inner.redo()
    }

    /// Whether the undo journal is empty (nothing to undo).
    pub fn journal_is_empty(&self) -> bool {
        self.inner.journal_is_empty()
    }

    /// Whether the redo stack is empty (nothing to redo).
    pub fn redo_is_empty(&self) -> bool {
        self.inner.redo_is_empty()
    }

    /// Why the stored history was refused. See [`EditStack::history_refusal`].
    pub fn history_refusal(&self) -> Option<&str> {
        self.inner.history_refusal()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    pub fn raw_develop(&self) -> Option<&RawDevelopRecipe> {
        self.inner.raw_develop()
    }

    pub fn set_raw_develop(&mut self, recipe: Option<RawDevelopRecipe>) {
        self.inner.set_raw_develop(recipe);
    }

    /// [`RenderVersion::V3`], [`RenderVersion::V5`] or [`RenderVersion::V6`].
    pub fn render_version(&self) -> RenderVersion {
        self.version
    }

    /// The same stack under `version`, which must be v3 or v4. Pixels of a
    /// saved stack change with the version, so only a migration calls this.
    pub(crate) fn with_version(mut self, version: RenderVersion) -> Self {
        debug_assert!(matches!(
            version,
            RenderVersion::V3 | RenderVersion::V5 | RenderVersion::V6
        ));
        self.version = version;
        self
    }

    /// A v3 stack around `inner`. See [`FinalCropStack::with_version`].
    pub(crate) fn from_inner(inner: FloatStack) -> Self {
        Self {
            inner,
            version: RenderVersion::V3,
        }
    }

    pub(crate) fn journal(&self) -> &[JournalEntry] {
        self.inner.journal()
    }

    pub(crate) fn redo_stack(&self) -> &[JournalEntry] {
        self.inner.redo_stack()
    }

    pub(crate) fn export_metadata(&self) -> ExportMetadata {
        self.inner.export_metadata()
    }
}

impl RenderVersion {
    /// The number stored in the sidecar for this version.
    pub fn as_u32(self) -> u32 {
        self as u32
    }
}

/// The v2 float stack record.
///
/// It forwards the editing API of [`EditStack`] (one op per kind, a journal,
/// redo) but never hands out the inner stack, so it cannot reach the byte
/// kernels. Whether an op can actually render in v2 is decided at render time
/// by [`render`](crate::render::render), which refuses ops not yet ported.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FloatStack {
    edits: EditStack,
    // Boxed: the recipe is several hundred bytes and most records have none.
    raw_develop: Option<Box<RawDevelopRecipe>>,
}

impl FloatStack {
    /// An empty v2 record.
    pub fn new() -> Self {
        Self::default()
    }

    /// Build from ops, validating each against its bounds.
    pub fn from_ops<I: IntoIterator<Item = Op>>(ops: I) -> Result<Self> {
        Ok(Self {
            edits: EditStack::from_ops(ops)?,
            raw_develop: None,
        })
    }

    /// The ops currently set, in canonical kind order.
    pub fn ops(&self) -> Vec<Op> {
        self.edits.ops()
    }

    /// The op of `kind`, if set.
    pub fn get(&self, kind: OpKind) -> Option<Op> {
        self.edits.get(kind)
    }

    /// Set an op, recording the change for undo.
    pub fn set(&mut self, op: Op) -> Result<Applied> {
        self.edits.set(op)
    }

    /// Set several ops as one undo step. See [`EditStack::set_group`].
    pub fn set_group<I: IntoIterator<Item = Op>>(
        &mut self,
        ops: I,
    ) -> Result<Option<JournalEntry>> {
        self.edits.set_group(ops)
    }

    /// Undo the most recent step.
    pub fn undo(&mut self) -> Result<Option<JournalEntry>> {
        self.edits.undo()
    }

    /// Redo the most recently undone step.
    pub fn redo(&mut self) -> Result<Option<JournalEntry>> {
        self.edits.redo()
    }

    /// Whether the undo journal is empty (nothing to undo).
    pub fn journal_is_empty(&self) -> bool {
        self.edits.journal_is_empty()
    }

    /// Whether the redo stack is empty (nothing to redo).
    pub fn redo_is_empty(&self) -> bool {
        self.edits.redo_is_empty()
    }

    /// Why the stored history was refused. See [`EditStack::history_refusal`].
    pub fn history_refusal(&self) -> Option<&str> {
        self.edits.history_refusal()
    }

    /// Whether no op is set.
    pub fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }

    /// The RAW develop recipe, when the source is a RAW file.
    pub fn raw_develop(&self) -> Option<&RawDevelopRecipe> {
        self.raw_develop.as_deref()
    }

    /// Set or clear the RAW develop recipe. The recipe is a property of the RAW
    /// source, not an op, so this is not journalled for undo.
    pub fn set_raw_develop(&mut self, recipe: Option<RawDevelopRecipe>) {
        self.raw_develop = recipe.map(Box::new);
    }

    /// Always [`RenderVersion::V2`].
    pub fn render_version(&self) -> RenderVersion {
        RenderVersion::V2
    }

    /// Wrap a stack the sidecar reader rebuilt. Crate-private so the inner
    /// stack can go in but never come back out.
    pub(crate) fn from_inner(edits: EditStack) -> Self {
        Self {
            edits,
            raw_develop: None,
        }
    }

    pub(crate) fn journal(&self) -> &[JournalEntry] {
        self.edits.journal()
    }

    pub(crate) fn redo_stack(&self) -> &[JournalEntry] {
        self.edits.redo_stack()
    }

    pub(crate) fn export_metadata(&self) -> ExportMetadata {
        self.edits.export_metadata()
    }
}

/// A stack record tagged with its render version. The variant is the stored
/// version field.
#[derive(Debug, Clone, PartialEq)]
pub enum StackRecord {
    /// A v1 byte-render record, or v4 when the stack's parity flag is set.
    V1(EditStack),
    /// A v2 float record.
    V2(FloatStack),
    /// A float record with straighten-before-final-crop geometry: v3, or v5
    /// and v6 with the Picasa-parity kernels. See [`FinalCropStack::render_version`].
    V3(FinalCropStack),
}

impl StackRecord {
    /// The render version of this record.
    pub fn render_version(&self) -> RenderVersion {
        match self {
            StackRecord::V1(stack) if stack.parity() => RenderVersion::V4,
            StackRecord::V1(_) => RenderVersion::V1,
            StackRecord::V2(_) => RenderVersion::V2,
            StackRecord::V3(stack) => stack.render_version(),
        }
    }

    /// The record grammar version, matched to the render version.
    pub fn schema_version(&self) -> u32 {
        match self {
            StackRecord::V1(stack) if stack.parity() => 4,
            StackRecord::V1(_) => 1,
            StackRecord::V2(_) => 2,
            StackRecord::V3(stack) => stack.render_version().as_u32(),
        }
    }
}

/// Explicitly migrate a v2 crop into the straightened v3 frame.
/// Calling this on v3 is an idempotent clone; v1 must first migrate to v2.
///
/// A non-identity Retouch is [`EditError::NotInRenderVersion`], since the record
/// could not render. The result holds no undo or redo steps: stored entries hold
/// crops in the unstraightened frame, so undoing one would install a wrong-frame
/// crop. V3 history starts here. A refused history stays refused, so a write of
/// the result still leaves those sections alone.
pub fn migrate_final_crop(record: &StackRecord, width: u32, height: u32) -> Result<StackRecord> {
    migrate_final_crop_with(record, width, height, false)
}

/// [`migrate_final_crop`], mapping the crop through the parity straighten
/// (size-keeping, zoomed to fill) when `parity` is set.
fn migrate_final_crop_with(
    record: &StackRecord,
    width: u32,
    height: u32,
    parity: bool,
) -> Result<StackRecord> {
    let StackRecord::V2(stack) = record else {
        return match record {
            StackRecord::V3(_) => Ok(record.clone()),
            StackRecord::V1(_) => Err(EditError::WrongRenderVersion {
                expected: RenderVersion::V2.as_u32(),
                found: RenderVersion::V1.as_u32(),
            }),
            StackRecord::V2(_) => unreachable!(),
        };
    };
    let mut migrated = stack.clone();
    let ops = stack.ops();
    ops.iter().try_for_each(refuse_retouch_in_v3)?;
    let crop = ops.iter().find_map(|op| match op {
        Op::Crop(rect) => Some(*rect),
        _ => None,
    });
    let deg = ops.iter().find_map(|op| match op {
        Op::Straighten(deg) => Some(*deg),
        _ => None,
    });
    if let (Some(crop), Some(deg)) = (crop, deg.filter(|deg| *deg != 0.0)) {
        let rotate = ops
            .iter()
            .find_map(|op| match op {
                Op::Rotate(r) => Some(*r),
                _ => None,
            })
            .unwrap_or(Rotate::None);
        let (w, h) = match rotate {
            Rotate::Cw90 | Rotate::Cw270 => (height, width),
            Rotate::None | Rotate::Cw180 => (width, height),
        };
        migrated.set(Op::Crop(crop_after_straighten(crop, w, h, deg, parity)))?;
    }
    migrated.edits.set_journal(Vec::new());
    migrated.edits.set_redo(Vec::new());
    Ok(StackRecord::V3(FinalCropStack::from_inner(migrated)))
}

/// WI-15: whether setting `op` on `stack` combines a non-zero Straighten
/// with a Crop that is not the whole photo. Version 1 draws crop before
/// straighten, so its crop cannot trim straighten's transparent corners.
pub fn combines_straighten_and_crop(stack: &EditStack, op: &Op) -> bool {
    let cropped = matches!(stack.get(OpKind::Crop), Some(Op::Crop(r)) if r != CropRect::FULL);
    let straightened = matches!(stack.get(OpKind::Straighten), Some(Op::Straighten(d)) if d != 0.0);
    match op {
        Op::Straighten(d) => *d != 0.0 && cropped,
        Op::Crop(r) => *r != CropRect::FULL && straightened,
        _ => false,
    }
}

/// WI-15: move a version 1 stack to version 3, or a version 4 stack to version 5 (the parity twin, so the kernels keep their family), whose order is rotate, then
/// straighten, then crop. Every op keeps its value. The gallery calls this
/// before it sets the second geometry op, so the stack holds a crop or a
/// straighten, not both, and [`migrate_final_crop`] leaves the crop rectangle
/// as stored. On version 3 that rectangle reads in the straightened frame, so
/// the kept area can shift a little when a straighten joins a crop. The
/// result holds no undo steps, as the migration rules.
///
/// The frozen version 1 renderer is not changed. A version 1 record that is
/// not edited renders as before. Only an edit that combines the two ops calls
/// this. A non-zero Retouch is [`EditError::NotInRenderVersion`]: that record
/// stays version 1.
pub fn promote_v1_to_final_crop(stack: &EditStack, width: u32, height: u32) -> Result<StackRecord> {
    let float = FloatStack::from_ops(stack.ops())?;
    let migrated = migrate_final_crop_with(&StackRecord::V2(float), width, height, stack.parity())?;
    match migrated {
        StackRecord::V3(out) if stack.parity() => {
            Ok(StackRecord::V3(out.with_version(RenderVersion::V5)))
        }
        other => Ok(other),
    }
}

fn crop_after_straighten(
    rect: CropRect,
    width: u32,
    height: u32,
    deg: f32,
    parity: bool,
) -> CropRect {
    use fotella_image::float::geometry;
    let (nw, nh) = geometry::straighten_size_with(width, height, deg, parity);
    let zoom = if parity {
        geometry::straighten_zoom(width, height, deg)
    } else {
        1.0
    };
    let (sin, cos) = (deg as f64).to_radians().sin_cos();
    let (cx, cy) = (width as f64 / 2.0, height as f64 / 2.0);
    let (dcx, dcy) = (nw as f64 / 2.0, nh as f64 / 2.0);
    let x0 = rect.x as f64 * width as f64;
    let y0 = rect.y as f64 * height as f64;
    let x1 = (rect.x + rect.w) as f64 * width as f64;
    let y1 = (rect.y + rect.h) as f64 * height as f64;
    let mut bounds = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for (x, y) in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
        let (dx, dy) = (x - cx, y - cy);
        let (tx, ty) = (
            (dx * cos - dy * sin) * zoom + dcx,
            (dx * sin + dy * cos) * zoom + dcy,
        );
        bounds.0 = bounds.0.min(tx);
        bounds.1 = bounds.1.min(ty);
        bounds.2 = bounds.2.max(tx);
        bounds.3 = bounds.3.max(ty);
    }
    if parity {
        // The parity canvas keeps its size and zooms about the centre, so the
        // crop keeps its size (a pixel is a pixel at the same scale as the
        // size-keeping straighten of the cropped frame) and follows the
        // rotated centre, held inside the frame.
        let (w, h) = (
            f64::from(rect.w).clamp(f64::EPSILON, 1.0),
            f64::from(rect.h).clamp(f64::EPSILON, 1.0),
        );
        let (mx, my) = (
            (bounds.0 + bounds.2) / 2.0 / nw as f64,
            (bounds.1 + bounds.3) / 2.0 / nh as f64,
        );
        return CropRect {
            x: (mx - w / 2.0).clamp(0.0, 1.0 - w) as f32,
            y: (my - h / 2.0).clamp(0.0, 1.0 - h) as f32,
            w: w as f32,
            h: h as f32,
        };
    }
    CropRect {
        x: (bounds.0 / nw as f64).clamp(0.0, 1.0) as f32,
        y: (bounds.1 / nh as f64).clamp(0.0, 1.0) as f32,
        w: ((bounds.2 - bounds.0) / nw as f64).clamp(f64::EPSILON, 1.0) as f32,
        h: ((bounds.3 - bounds.1) / nh as f64).clamp(f64::EPSILON, 1.0) as f32,
    }
}
