//! Shared reservations for every byte stored below the managed sessions root.

use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Debug)]
pub(super) struct Limits {
    pub segment_us: u64,
    pub segment_bytes: u64,
    pub total_bytes: u64,
    pub footer_bytes: u64,
    pub resume_bytes: u64,
    pub retention_ms: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            segment_us: 600 * 1_000_000,
            segment_bytes: 64 * 1024 * 1024,
            total_bytes: 512 * 1024 * 1024,
            footer_bytes: 4096,
            resume_bytes: 16 * 1024 * 1024,
            retention_ms: 7 * 24 * 60 * 60 * 1000,
        }
    }
}

impl Limits {
    pub fn cleanup_target(self) -> u64 {
        self.total_bytes
            .saturating_sub(self.segment_bytes.saturating_mul(2))
    }
}

pub(super) struct Budget {
    used: AtomicU64,
    limit: u64,
}

impl Budget {
    pub fn new(initial: u64, total: u64) -> Self {
        Self {
            used: AtomicU64::new(initial),
            limit: total,
        }
    }

    /// A reservation is acquired before any corresponding file write occurs.
    pub fn try_reserve(&self, bytes: u64) -> bool {
        self.used
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_add(bytes).filter(|next| *next <= self.limit)
            })
            .is_ok()
    }

    /// Return unused reservations or bytes from a successfully removed file.
    pub fn release(&self, bytes: u64) {
        let _ = self
            .used
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_sub(bytes)
            });
    }

    pub fn used(&self) -> u64 {
        self.used.load(Ordering::Relaxed)
    }

    pub fn remaining(&self) -> u64 {
        self.limit.saturating_sub(self.used())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reservations_include_the_footer_and_fail_without_changing_usage() {
        let budget = Budget::new(20, 100);
        assert!(budget.try_reserve(16));
        assert!(budget.try_reserve(60));
        assert!(!budget.try_reserve(5));
        assert_eq!(budget.used(), 96);
        assert_eq!(budget.remaining(), 4);
        budget.release(16);
        assert!(budget.try_reserve(20));
        assert_eq!(budget.used(), 100);
    }

    #[test]
    fn overflow_and_preexisting_excess_never_grant_a_reservation() {
        let budget = Budget::new(u64::MAX - 2, u64::MAX);
        assert!(!budget.try_reserve(3));
        assert_eq!(budget.used(), u64::MAX - 2);
        let budget = Budget::new(101, 100);
        assert!(!budget.try_reserve(1));
        assert_eq!(budget.remaining(), 0);
        budget.release(2);
        assert!(budget.try_reserve(1));
    }

    #[test]
    fn an_excessive_return_keeps_the_conservative_usage() {
        let budget = Budget::new(80, 100);
        budget.release(81);
        assert_eq!(budget.used(), 80);
        assert!(!budget.try_reserve(21));
    }

    #[test]
    fn concurrent_writers_share_one_exact_limit() {
        let budget = std::sync::Arc::new(Budget::new(0, 128));
        let workers: Vec<_> = (0..8)
            .map(|_| {
                let budget = budget.clone();
                std::thread::spawn(move || (0..64).filter(|_| budget.try_reserve(1)).count())
            })
            .collect();
        let granted: usize = workers.into_iter().map(|w| w.join().unwrap()).sum();
        assert_eq!(granted, 128);
        assert_eq!(budget.used(), 128);
    }

    #[test]
    fn cleanup_headroom_is_derived_from_the_two_segment_reservations() {
        assert_eq!(Limits::default().cleanup_target(), 384 * 1024 * 1024);
        assert_eq!(
            Limits {
                total_bytes: 100,
                segment_bytes: 60,
                ..Limits::default()
            }
            .cleanup_target(),
            0
        );
    }
}
