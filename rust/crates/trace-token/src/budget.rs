// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Token budget validation and deterministic allocation across sections.
//!
//! The allocator solves a small water-filling problem: every request has a
//! non-zero integer weight, a reserved minimum and an optional maximum. After
//! reserving every minimum, the remaining budget is handed out in proportion
//! to weights using integer largest-remainder arithmetic (Hamilton method),
//! respecting per-section caps. Ties break by request index, so results are
//! exact, overflow-checked and independent of hash maps, floats or threading.

use std::collections::BTreeSet;
use std::fmt;

/// A validated total token budget. Zero is rejected at construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TokenBudget {
    limit: usize,
}

impl TokenBudget {
    /// Creates a budget of `limit` estimated tokens.
    ///
    /// # Errors
    ///
    /// Returns [`BudgetError::ZeroLimit`] when `limit == 0`. Use [`fit_text`]
    /// directly (or leave a section without content) when a zero allowance is
    /// genuinely wanted.
    ///
    /// [`fit_text`]: crate::truncate::fit_text
    pub fn new(limit: usize) -> Result<Self, BudgetError> {
        if limit == 0 {
            Err(BudgetError::ZeroLimit)
        } else {
            Ok(Self { limit })
        }
    }

    /// The total number of estimated tokens available.
    pub const fn limit(self) -> usize {
        self.limit
    }
}

/// Errors produced by budget construction and allocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BudgetError {
    /// A [`TokenBudget`] was constructed with a zero limit.
    ZeroLimit,
    /// A request at `index` has weight `0`; every section must have a
    /// positive share weight.
    ZeroWeight {
        /// Position in the request slice.
        index: usize,
    },
    /// Two requests share the same `key`.
    DuplicateKey(String),
    /// A request declares `max_tokens < min_tokens`.
    InvalidRange {
        /// Position in the request slice.
        index: usize,
        /// Declared floor.
        min_tokens: usize,
        /// Declared ceiling.
        max_tokens: usize,
    },
    /// Summing floors overflowed `usize`.
    Overflow,
    /// The sum of all floors exceeds the available budget.
    InsufficientBudget {
        /// Sum of `min_tokens` across requests.
        required: usize,
        /// Budget limit.
        available: usize,
    },
}

impl fmt::Display for BudgetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroLimit => write!(f, "token budget must be greater than zero"),
            Self::ZeroWeight { index } => write!(f, "request {index} has zero weight"),
            Self::DuplicateKey(key) => write!(f, "duplicate allocation key {key:?}"),
            Self::InvalidRange {
                index,
                min_tokens,
                max_tokens,
            } => write!(
                f,
                "request {index} has max_tokens {max_tokens} below min_tokens {min_tokens}"
            ),
            Self::Overflow => write!(f, "allocation arithmetic overflowed"),
            Self::InsufficientBudget {
                required,
                available,
            } => write!(
                f,
                "minimum allocation {required} exceeds available budget {available}"
            ),
        }
    }
}

impl std::error::Error for BudgetError {}

/// One section's claim on the shared budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllocationRequest {
    /// Stable section identifier, unique within a call.
    pub key: String,
    /// Relative share weight; must be `>= 1`.
    pub weight: u32,
    /// Tokens reserved before proportional sharing.
    pub min_tokens: usize,
    /// Hard ceiling for this request; must be `>= min_tokens`.
    pub max_tokens: usize,
}

impl AllocationRequest {
    /// Starts a request with weight `weight`, zero minimum and no ceiling.
    pub fn new(key: impl Into<String>, weight: u32) -> Self {
        Self {
            key: key.into(),
            weight,
            min_tokens: 0,
            max_tokens: usize::MAX,
        }
    }

    /// Reserves `min_tokens` before any proportional sharing.
    pub fn with_min_tokens(mut self, min_tokens: usize) -> Self {
        self.min_tokens = min_tokens;
        self
    }

    /// Caps this section at `max_tokens`.
    pub fn with_max_tokens(mut self, max_tokens: usize) -> Self {
        self.max_tokens = max_tokens;
        self
    }
}

/// Tokens granted to one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionAllocation {
    /// Request key.
    pub key: String,
    /// Granted tokens, including the reserved minimum.
    pub tokens: usize,
}

/// Result of [`allocate_budget`], preserving request order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllocationPlan {
    /// One entry per request, in input order.
    pub allocations: Vec<SectionAllocation>,
    /// Budget left over because every request reached its ceiling.
    pub unallocated: usize,
}

impl AllocationPlan {
    /// Looks up the tokens granted to `key`.
    pub fn tokens_for(&self, key: &str) -> Option<usize> {
        self.allocations
            .iter()
            .find(|allocation| allocation.key == key)
            .map(|allocation| allocation.tokens)
    }

    /// Sum of granted tokens. Never exceeds the budget limit.
    pub fn total_allocated(&self) -> usize {
        self.allocations
            .iter()
            .map(|allocation| allocation.tokens)
            .sum()
    }
}

/// Allocates `budget` across `requests` deterministically.
///
/// Every request first receives its `min_tokens`. The remainder is shared in
/// proportion to `weight` using largest-remainder integer rounding, capped by
/// each request's `max_tokens`; any budget that cannot be placed because all
/// requests are capped is reported as [`AllocationPlan::unallocated`].
///
/// # Errors
///
/// Returns a [`BudgetError`] for zero weights, duplicate keys, inverted
/// ranges, overflow, or when the sum of minimums exceeds the budget. An empty
/// request slice is valid and leaves the whole budget unallocated.
///
/// # Examples
///
/// ```
/// use trace_token::{allocate_budget, AllocationRequest, TokenBudget};
///
/// let budget = TokenBudget::new(100).unwrap();
/// let requests = vec![
///     AllocationRequest::new("a", 1).with_min_tokens(10),
///     AllocationRequest::new("b", 1).with_min_tokens(10),
/// ];
/// let plan = allocate_budget(budget, &requests).unwrap();
/// assert_eq!(plan.tokens_for("a"), Some(50));
/// assert_eq!(plan.tokens_for("b"), Some(50));
/// assert_eq!(plan.unallocated, 0);
/// ```
pub fn allocate_budget(
    budget: TokenBudget,
    requests: &[AllocationRequest],
) -> Result<AllocationPlan, BudgetError> {
    let total = budget.limit();
    let mut seen = BTreeSet::new();
    let mut required = 0usize;

    for (index, request) in requests.iter().enumerate() {
        if request.weight == 0 {
            return Err(BudgetError::ZeroWeight { index });
        }
        if request.max_tokens < request.min_tokens {
            return Err(BudgetError::InvalidRange {
                index,
                min_tokens: request.min_tokens,
                max_tokens: request.max_tokens,
            });
        }
        if !seen.insert(request.key.as_str()) {
            return Err(BudgetError::DuplicateKey(request.key.clone()));
        }
        required = required
            .checked_add(request.min_tokens)
            .ok_or(BudgetError::Overflow)?;
    }

    if required > total {
        return Err(BudgetError::InsufficientBudget {
            required,
            available: total,
        });
    }

    let mut allocated: Vec<usize> = requests.iter().map(|r| r.min_tokens).collect();
    let mut remaining = total - required;

    while remaining > 0 {
        let active: Vec<usize> = requests
            .iter()
            .enumerate()
            .filter(|(index, request)| allocated[*index] < request.max_tokens)
            .map(|(index, _)| index)
            .collect();
        if active.is_empty() {
            break;
        }

        let total_weight: u128 = active
            .iter()
            .map(|&index| u128::from(requests[index].weight))
            .sum();
        let mut granted = vec![0usize; requests.len()];
        let mut remainders: Vec<(usize, u128)> = Vec::with_capacity(active.len());
        let mut used = 0usize;

        for &index in &active {
            let capacity = requests[index].max_tokens - allocated[index];
            let share_numerator = (remaining as u128) * u128::from(requests[index].weight);
            let floor = share_numerator / total_weight;
            let grant = usize::try_from(floor).unwrap_or(usize::MAX).min(capacity);
            granted[index] = grant;
            used += grant;
            remainders.push((index, share_numerator % total_weight));
        }

        // Largest remainder first, then lower request index for stable ties.
        remainders.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let mut leftover = remaining - used;
        for &(index, _) in &remainders {
            if leftover == 0 {
                break;
            }
            let capacity_after = requests[index].max_tokens - allocated[index] - granted[index];
            if capacity_after > 0 {
                granted[index] += 1;
                leftover -= 1;
            }
        }

        let mut progressed = false;
        for &index in &active {
            if granted[index] > 0 {
                allocated[index] += granted[index];
                progressed = true;
            }
        }
        if !progressed {
            break;
        }

        let allocated_sum: usize = allocated.iter().sum();
        let next_remaining = total - allocated_sum;
        if next_remaining >= remaining {
            // Defensive: cannot happen while a positive grant was made, but
            // guarantees termination if invariants ever change.
            break;
        }
        remaining = next_remaining;
    }

    let allocations = requests
        .iter()
        .enumerate()
        .map(|(index, request)| SectionAllocation {
            key: request.key.clone(),
            tokens: allocated[index],
        })
        .collect();
    let allocated_sum: usize = allocated.iter().sum();
    Ok(AllocationPlan {
        allocations,
        unallocated: total - allocated_sum,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budget(limit: usize) -> TokenBudget {
        TokenBudget::new(limit).unwrap()
    }

    #[test]
    fn zero_budget_is_rejected() {
        assert_eq!(TokenBudget::new(0), Err(BudgetError::ZeroLimit));
        assert_eq!(budget(1).limit(), 1);
    }

    #[test]
    fn empty_requests_leave_budget_unallocated() {
        let plan = allocate_budget(budget(77), &[]).unwrap();
        assert!(plan.allocations.is_empty());
        assert_eq!(plan.unallocated, 77);
        assert_eq!(plan.total_allocated(), 0);
    }

    #[test]
    fn equal_weights_split_evenly_and_odd_remainder_goes_first() {
        let requests = vec![
            AllocationRequest::new("a", 1),
            AllocationRequest::new("b", 1),
        ];
        let plan = allocate_budget(budget(11), &requests).unwrap();
        assert_eq!(plan.tokens_for("a"), Some(6));
        assert_eq!(plan.tokens_for("b"), Some(5));
        assert_eq!(plan.unallocated, 0);
    }

    #[test]
    fn weighted_split_uses_largest_remainder() {
        let requests = vec![
            AllocationRequest::new("a", 1),
            AllocationRequest::new("b", 3),
        ];
        let plan = allocate_budget(budget(6), &requests).unwrap();
        // Floors: a=1, b=4, leftover 1 goes to b (remainder 2/4 vs 2/4? tie -> a).
        assert_eq!(plan.tokens_for("a"), Some(2));
        assert_eq!(plan.tokens_for("b"), Some(4));
        assert_eq!(plan.total_allocated(), 6);
    }

    #[test]
    fn mins_are_reserved_before_sharing() {
        let requests = vec![
            AllocationRequest::new("a", 1).with_min_tokens(30),
            AllocationRequest::new("b", 1).with_min_tokens(0),
        ];
        let plan = allocate_budget(budget(40), &requests).unwrap();
        assert_eq!(plan.tokens_for("a"), Some(35));
        assert_eq!(plan.tokens_for("b"), Some(5));
    }

    #[test]
    fn caps_redistribute_leftover_to_uncapped_requests() {
        let requests = vec![
            AllocationRequest::new("small", 1)
                .with_min_tokens(0)
                .with_max_tokens(10),
            AllocationRequest::new("large", 1),
        ];
        let plan = allocate_budget(budget(100), &requests).unwrap();
        assert_eq!(plan.tokens_for("small"), Some(10));
        assert_eq!(plan.tokens_for("large"), Some(90));
        assert_eq!(plan.unallocated, 0);
    }

    #[test]
    fn all_capped_reports_unallocated() {
        let requests = vec![
            AllocationRequest::new("a", 1).with_max_tokens(5),
            AllocationRequest::new("b", 2).with_max_tokens(5),
        ];
        let plan = allocate_budget(budget(100), &requests).unwrap();
        assert_eq!(plan.tokens_for("a"), Some(5));
        assert_eq!(plan.tokens_for("b"), Some(5));
        assert_eq!(plan.unallocated, 90);
    }

    #[test]
    fn invalid_requests_report_specific_errors() {
        let zero_weight = vec![AllocationRequest::new("a", 0)];
        assert_eq!(
            allocate_budget(budget(10), &zero_weight),
            Err(BudgetError::ZeroWeight { index: 0 })
        );

        let inverted = vec![AllocationRequest::new("a", 1)
            .with_min_tokens(10)
            .with_max_tokens(5)];
        assert_eq!(
            allocate_budget(budget(10), &inverted),
            Err(BudgetError::InvalidRange {
                index: 0,
                min_tokens: 10,
                max_tokens: 5
            })
        );

        let duplicate = vec![
            AllocationRequest::new("a", 1),
            AllocationRequest::new("a", 2),
        ];
        assert_eq!(
            allocate_budget(budget(10), &duplicate),
            Err(BudgetError::DuplicateKey("a".into()))
        );
    }

    #[test]
    fn insufficient_budget_and_overflow_are_errors() {
        let requests = vec![
            AllocationRequest::new("a", 1).with_min_tokens(6),
            AllocationRequest::new("b", 1).with_min_tokens(6),
        ];
        assert_eq!(
            allocate_budget(budget(10), &requests),
            Err(BudgetError::InsufficientBudget {
                required: 12,
                available: 10
            })
        );

        let overflow = vec![
            AllocationRequest::new("a", 1).with_min_tokens(usize::MAX),
            AllocationRequest::new("b", 1).with_min_tokens(1),
        ];
        assert_eq!(
            allocate_budget(budget(usize::MAX), &overflow),
            Err(BudgetError::Overflow)
        );
    }

    #[test]
    fn min_is_always_allocated_at_least() {
        let requests = vec![AllocationRequest::new("a", 5)
            .with_min_tokens(7)
            .with_max_tokens(7)];
        let plan = allocate_budget(budget(7), &requests).unwrap();
        assert_eq!(plan.tokens_for("a"), Some(7));
        assert_eq!(plan.unallocated, 0);
    }
}
