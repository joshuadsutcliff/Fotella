//! Neutral output-job types, reachable by print and video without either
//! depending on the other.

/// Identifies one output job.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OutputJobId(pub u64);

/// Progress through the units of an output job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputProgress {
    pub completed_units: u64,
    pub total_units: u64,
}

/// The lifecycle of an output job. `R` is the success report and `E` the
/// failure type, both chosen by the producing crate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputJobState<R, E> {
    Queued,
    Reserving,
    Rendering(OutputProgress),
    Flushing,
    Validating,
    Publishing,
    Submitting,
    Succeeded(R),
    Unknown { reason: String },
    Cancelled,
    Failed(E),
}

impl<R, E> OutputJobState<R, E> {
    /// The serialized state token (plan section 3.10).
    pub fn token(&self) -> &'static str {
        match self {
            OutputJobState::Queued => "queued",
            OutputJobState::Reserving => "reserving",
            OutputJobState::Rendering(_) => "rendering",
            OutputJobState::Flushing => "flushing",
            OutputJobState::Validating => "validating",
            OutputJobState::Publishing => "publishing",
            OutputJobState::Submitting => "submitting",
            OutputJobState::Succeeded(_) => "succeeded",
            OutputJobState::Unknown { .. } => "unknown",
            OutputJobState::Cancelled => "cancelled",
            OutputJobState::Failed(_) => "failed",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_tokens_match_the_plan() {
        let p = OutputProgress {
            completed_units: 1,
            total_units: 2,
        };
        let s: Vec<OutputJobState<(), ()>> = vec![
            OutputJobState::Queued,
            OutputJobState::Reserving,
            OutputJobState::Rendering(p),
            OutputJobState::Flushing,
            OutputJobState::Validating,
            OutputJobState::Publishing,
            OutputJobState::Submitting,
            OutputJobState::Succeeded(()),
            OutputJobState::Unknown {
                reason: String::new(),
            },
            OutputJobState::Cancelled,
            OutputJobState::Failed(()),
        ];
        let t: Vec<&str> = s.iter().map(|x| x.token()).collect();
        assert_eq!(
            t,
            [
                "queued",
                "reserving",
                "rendering",
                "flushing",
                "validating",
                "publishing",
                "submitting",
                "succeeded",
                "unknown",
                "cancelled",
                "failed"
            ]
        );
    }
}
