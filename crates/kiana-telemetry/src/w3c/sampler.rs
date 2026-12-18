//! 按追踪标识作出采样决定，使同一条追踪中的采样结果可复现。

use super::{TraceId, TraceParent};

/// Decides whether a span's W3C sampled flag should be set.
pub trait Sampler: Send + Sync {
    fn should_sample(&self, trace_id: TraceId, parent: Option<&TraceParent>) -> bool;
}

/// Samples every span.
#[derive(Debug, Clone, Copy, Default)]
pub struct AlwaysOn;

impl Sampler for AlwaysOn {
    fn should_sample(&self, _: TraceId, _: Option<&TraceParent>) -> bool {
        true
    }
}

/// Samples no spans.
#[derive(Debug, Clone, Copy, Default)]
pub struct AlwaysOff;

impl Sampler for AlwaysOff {
    fn should_sample(&self, _: TraceId, _: Option<&TraceParent>) -> bool {
        false
    }
}

/// Selects a deterministic fraction of trace IDs.
#[derive(Debug, Clone, Copy)]
pub struct TraceIdRatioBased {
    threshold: u64,
}

impl TraceIdRatioBased {
    /// Clamps the ratio to `0.0..=1.0`. A NaN ratio samples no traces.
    pub fn new(ratio: f64) -> Self {
        Self {
            threshold: (ratio.clamp(0.0, 1.0) * (1u64 << 62) as f64) as u64,
        }
    }
}

impl Sampler for TraceIdRatioBased {
    fn should_sample(&self, trace_id: TraceId, _: Option<&TraceParent>) -> bool {
        let suffix = u64::from_be_bytes(trace_id.0[8..].try_into().expect("8 bytes"));
        // A UUID v4 fixes the top two bits of this suffix to the variant bits.
        (suffix & ((1u64 << 62) - 1)) < self.threshold
    }
}

/// Inherits an existing parent's decision and delegates root spans to `root`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ParentBased<S = AlwaysOn> {
    root: S,
}

impl<S: Sampler> ParentBased<S> {
    pub fn new(root: S) -> Self {
        Self { root }
    }
}

impl<S: Sampler> Sampler for ParentBased<S> {
    fn should_sample(&self, trace_id: TraceId, parent: Option<&TraceParent>) -> bool {
        parent.map_or_else(
            || self.root.should_sample(trace_id, None),
            TraceParent::is_sampled,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::w3c::{TRACE_FLAG_SAMPLED, TraceContext};

    #[test]
    fn ratio_selects_a_stable_nested_set() {
        let low = TraceId::from_hex("56fcfd69dc73434b8fffffffffffffff").unwrap();
        let middle = TraceId::from_hex("56fcfd69dc73434b9000000000000000").unwrap();
        let high = TraceId::from_hex("56fcfd69dc73434bbfffffffffffffff").unwrap();
        assert!(!TraceIdRatioBased::new(0.0).should_sample(low, None));
        assert!(!TraceIdRatioBased::new(f64::NAN).should_sample(low, None));
        assert!(TraceIdRatioBased::new(0.25).should_sample(low, None));
        assert!(!TraceIdRatioBased::new(0.25).should_sample(middle, None));
        assert!(TraceIdRatioBased::new(0.5).should_sample(middle, None));
        assert!(!TraceIdRatioBased::new(0.5).should_sample(high, None));
        assert!(TraceIdRatioBased::new(1.0).should_sample(high, None));
    }

    #[test]
    fn default_children_inherit_sampling_and_custom_samplers_can_override_it() {
        let mut root = TraceContext::new_root_with_sampler(&ParentBased::new(AlwaysOff));
        root.traceparent.flags |= 0x04;
        assert!(!root.is_sampled());
        assert!(!root.child().is_sampled());
        let child = root.child_with_sampler(&AlwaysOn);
        assert_eq!(child.traceparent.flags, 0x04 | TRACE_FLAG_SAMPLED);
        assert!(
            child
                .child_with_sampler(&ParentBased::new(AlwaysOff))
                .is_sampled()
        );
        assert!(!child.child_with_sampler(&AlwaysOff).is_sampled());
    }
}
