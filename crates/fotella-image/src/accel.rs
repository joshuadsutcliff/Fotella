//! The seam between the render executor and a preview accelerator.
//!
//! [`PixelKernel`] describes a pixel-local float operation as data, with its
//! CPU reference ([`PixelKernel::apply_cpu`]), which calls the same tone
//! kernel the canonical render calls. [`PixelAccelerator`] is what a device
//! implements: run a sequence of kernels over one frame and say what it
//! leased, or say why it could not. The executor depends on this trait and
//! never on a graphics API, so a build or a machine without a GPU still
//! compiles and reports the reason.

use fotella_core::MemoryGovernor;

use crate::float::tone;
use crate::linear::{LinearImage, LinearImageError};

/// A pixel-local operation with a GPU implementation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PixelKernel {
    /// Linear exposure gain `2^stops`.
    Exposure {
        /// Stops.
        stops: f32,
    },
    /// Contrast about 0.18.
    Contrast {
        /// Multiplier.
        mult: f32,
    },
    /// Von Kries red and blue gains.
    WhiteBalance {
        /// Shift, `[-100, 100]`.
        shift: f32,
    },
    /// Saturation about Rec.709 luminance.
    Saturation {
        /// Multiplier.
        mult: f32,
    },
    /// Linear-light black and white points.
    Levels {
        /// Black point.
        black: f32,
        /// White point.
        white: f32,
    },
}

impl PixelKernel {
    /// The kernel's name, as the dispatch log records it.
    pub fn name(&self) -> &'static str {
        match self {
            PixelKernel::Exposure { .. } => "exposure",
            PixelKernel::Contrast { .. } => "contrast",
            PixelKernel::WhiteBalance { .. } => "white_balance",
            PixelKernel::Saturation { .. } => "saturation",
            PixelKernel::Levels { .. } => "levels",
        }
    }

    /// Run the canonical CPU kernel.
    pub fn apply_cpu(&self, image: &mut LinearImage) -> Result<(), LinearImageError> {
        match *self {
            PixelKernel::Exposure { stops } => tone::exposure(image, stops),
            PixelKernel::Contrast { mult } => tone::contrast(image, mult),
            PixelKernel::WhiteBalance { shift } => tone::white_balance(image, shift),
            PixelKernel::Saturation { mult } => tone::saturation(image, mult),
            PixelKernel::Levels { black, white } => tone::levels(image, black, white),
        }
    }

    /// Check the parameters the way the CPU kernel does, without touching a
    /// pixel, so a device never runs a kernel the CPU would refuse.
    pub fn validate(&self) -> Result<(), LinearImageError> {
        let mut probe = LinearImage::from_linear_rgba(1, 1, vec![[0.5, 0.5, 0.5, 1.0]])?;
        self.apply_cpu(&mut probe)
    }
}

/// What a device run leased and did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcceleratorRun {
    /// Bytes of GPU buffers requested from the driver, leased from the
    /// governor as GPU memory before they were created. Exact.
    pub requested_bytes: u64,
    /// The driver's padding over the requested bytes plus the pipeline and
    /// bind group allowance, charged by the device's overhead model and
    /// leased with them: it covers every reading taken on the one measured
    /// device and is an estimate elsewhere. Device memory only.
    pub padding_estimate_bytes: u64,
    /// Kernel dispatches submitted.
    pub dispatches: u32,
}

/// A device that runs [`PixelKernel`]s.
pub trait PixelAccelerator: Send + Sync {
    /// The device, for the report.
    fn device(&self) -> String;

    /// The bytes [`Self::run`] would lease for `kernels` kernels over a
    /// `width` by `height` frame, padding included, or why the device cannot
    /// take the frame.
    fn lease_bytes(&self, width: u32, height: u32, kernels: usize) -> Result<u64, String>;

    /// Run `kernels` in order over `image`, leasing from `governor` first.
    /// On `Err` the image is unchanged and the caller runs the CPU kernels.
    fn run(
        &self,
        image: &mut LinearImage,
        kernels: &[PixelKernel],
        governor: &MemoryGovernor,
    ) -> Result<AcceleratorRun, String>;
}
