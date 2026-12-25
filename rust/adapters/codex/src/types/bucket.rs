use std::ops::{Add, AddAssign, Index, IndexMut};

use super::{CodexRawUsage, CodexServiceTier};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CodexUsageBucket {
    pub input_tokens: u64,
    pub cached_input_tokens: u64,
    pub cache_creation_tokens: u64,
    pub output_tokens: u64,
    pub long_context_input_tokens: u64,
    pub long_context_cached_input_tokens: u64,
    pub long_context_cache_creation_tokens: u64,
    pub long_context_output_tokens: u64,
}

impl CodexUsageBucket {
    pub(super) const fn can_add(&self, other: &Self) -> bool {
        self.input_tokens <= u64::MAX - other.input_tokens
            && self.output_tokens <= u64::MAX - other.output_tokens
    }

    pub(crate) fn from_usage(usage: CodexRawUsage, is_long_context: bool) -> Self {
        Self {
            input_tokens: usage.input_tokens,
            cached_input_tokens: usage.cached_input_tokens,
            cache_creation_tokens: usage.cache_creation_tokens,
            output_tokens: usage.output_tokens,
            long_context_input_tokens: if is_long_context {
                usage.input_tokens
            } else {
                0
            },
            long_context_cached_input_tokens: if is_long_context {
                usage.cached_input_tokens
            } else {
                0
            },
            long_context_cache_creation_tokens: if is_long_context {
                usage.cache_creation_tokens
            } else {
                0
            },
            long_context_output_tokens: if is_long_context {
                usage.output_tokens
            } else {
                0
            },
        }
    }
}

impl AddAssign for CodexUsageBucket {
    fn add_assign(&mut self, other: Self) {
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.cached_input_tokens = self
            .cached_input_tokens
            .saturating_add(other.cached_input_tokens);
        self.cache_creation_tokens = self
            .cache_creation_tokens
            .saturating_add(other.cache_creation_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        self.long_context_input_tokens = self
            .long_context_input_tokens
            .saturating_add(other.long_context_input_tokens);
        self.long_context_cached_input_tokens = self
            .long_context_cached_input_tokens
            .saturating_add(other.long_context_cached_input_tokens);
        self.long_context_cache_creation_tokens = self
            .long_context_cache_creation_tokens
            .saturating_add(other.long_context_cache_creation_tokens);
        self.long_context_output_tokens = self
            .long_context_output_tokens
            .saturating_add(other.long_context_output_tokens);
    }
}

impl Add for CodexUsageBucket {
    type Output = Self;

    fn add(mut self, other: Self) -> Self {
        self += other;
        self
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TierBuckets([CodexUsageBucket; 4]);

impl CodexServiceTier {
    const ALL: [Self; 4] = [Self::Standard, Self::Fast, Self::Flex, Self::Ultrafast];

    const fn index(self) -> usize {
        match self {
            Self::Standard => 0,
            Self::Fast => 1,
            Self::Flex => 2,
            Self::Ultrafast => 3,
        }
    }

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Fast => "fast",
            Self::Flex => "flex",
            Self::Ultrafast => "ultrafast",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct RecordedTierUsage {
    tiers: TierBuckets,
    recorded: [bool; 4],
    unrecorded: CodexUsageBucket,
}

impl RecordedTierUsage {
    pub(crate) fn add(&mut self, tier: Option<CodexServiceTier>, usage: CodexUsageBucket) {
        match tier {
            Some(tier) => {
                self.tiers[tier] += usage;
                self.recorded[tier.index()] = true;
            }
            None => self.unrecorded += usage,
        }
    }

    pub(crate) fn has_recorded(&self) -> bool {
        self.recorded.contains(&true)
    }

    pub(crate) fn iter(
        &self,
    ) -> impl Iterator<Item = (Option<CodexServiceTier>, CodexUsageBucket)> {
        CodexServiceTier::ALL
            .into_iter()
            .filter(|tier| self.recorded[tier.index()])
            .map(|tier| (Some(tier), self.tiers[tier]))
            .chain(
                (self.unrecorded != CodexUsageBucket::default()).then_some((None, self.unrecorded)),
            )
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ConfiguredTiers(u8);

impl ConfiguredTiers {
    pub(crate) fn single(self) -> Option<CodexServiceTier> {
        (self.0.count_ones() == 1).then(|| CodexServiceTier::ALL[self.0.trailing_zeros() as usize])
    }

    pub(crate) const fn is_mixed(self) -> bool {
        self.0.count_ones() > 1
    }

    pub(crate) const fn contains(self, tier: CodexServiceTier) -> bool {
        self.0 & (1 << tier.index()) != 0
    }

    pub(crate) fn merge(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

impl From<Option<CodexServiceTier>> for ConfiguredTiers {
    fn from(tier: Option<CodexServiceTier>) -> Self {
        Self(tier.map_or(0, |tier| 1 << tier.index()))
    }
}

impl Index<CodexServiceTier> for TierBuckets {
    type Output = CodexUsageBucket;

    fn index(&self, tier: CodexServiceTier) -> &Self::Output {
        &self.0[tier.index()]
    }
}

impl IndexMut<CodexServiceTier> for TierBuckets {
    fn index_mut(&mut self, tier: CodexServiceTier) -> &mut Self::Output {
        &mut self.0[tier.index()]
    }
}

impl AddAssign for TierBuckets {
    fn add_assign(&mut self, other: Self) {
        for (target, source) in self.0.iter_mut().zip(other.0) {
            *target += source;
        }
    }
}
