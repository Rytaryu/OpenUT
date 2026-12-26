//! Session-local torso and foot labels from tracked poses only.
//!
//! This module keeps no poses: accepted votes contain device numbers only.
//! The caller supplies the exact three connected OpenUT trackers after applying
//! reference eligibility and runaway exclusion, or an empty slice otherwise.

use std::collections::{BTreeMap, VecDeque};

use super::{Params, Reference, ReferenceId, finite, ridge, seconds};
use crate::Vec3;

/// Coordinate-free state for diagnostics. Vote counts are cumulative since the
/// last reset; side votes belong to the currently selected torso, when known.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PartStatus {
    pub torso: Option<u32>,
    pub left: Option<u32>,
    pub right: Option<u32>,
    pub torso_votes: u64,
    pub side_votes: u64,
    /// Reassignments over this classifier's lifetime, including before resets.
    pub changes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartEventKind {
    Decided,
    Changed,
    Reset,
}

/// Separate from the existing position-estimation event stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PartEvent {
    pub at_us: u64,
    pub kind: PartEventKind,
    pub status: PartStatus,
}

#[derive(Clone, Debug)]
struct Votes<T> {
    total: u64,
    counts: BTreeMap<T, u64>,
    recent: VecDeque<T>,
}

impl<T> Default for Votes<T> {
    fn default() -> Self {
        Self {
            total: 0,
            counts: BTreeMap::new(),
            recent: VecDeque::new(),
        }
    }
}

impl<T: Ord + Copy> Votes<T> {
    fn push(&mut self, value: T, window: usize) {
        self.total = self.total.saturating_add(1);
        let count = self.counts.entry(value).or_default();
        *count = count.saturating_add(1);
        self.recent.push_back(value);
        while self.recent.len() > window {
            self.recent.pop_front();
        }
    }

    fn winner(counts: &BTreeMap<T, u64>, total: u64, agreement: f64) -> Option<T> {
        let (&value, &count) = counts.iter().max_by(|a, b| a.1.cmp(b.1))?;
        (total > 0 && count as f64 / total as f64 >= agreement).then_some(value)
    }

    fn initial(&self, params: &Params) -> Option<T> {
        (self.total >= params.part_votes)
            .then(|| Self::winner(&self.counts, self.total, params.part_agree))
            .flatten()
    }

    fn recent(&self, minimum: usize, agreement: f64) -> Option<T> {
        if self.recent.len() < minimum {
            return None;
        }
        let mut counts = BTreeMap::new();
        for &value in &self.recent {
            *counts.entry(value).or_insert(0u64) += 1;
        }
        Self::winner(&counts, self.recent.len() as u64, agreement)
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct Parts {
    bucket: Option<u64>,
    torso: Option<u32>,
    left: Option<u32>,
    right: Option<u32>,
    torso_votes: Votes<u32>,
    side_votes: BTreeMap<u32, Votes<(u32, u32)>>,
    /// After changing torso, old side votes must not immediately restore a
    /// historical assignment. Re-decide from the recent torso-tagged votes.
    sides_from_recent: bool,
    changes: u64,
    vote: Option<(u64, u32, u32, u32)>,
}

impl Parts {
    pub(super) fn vote_matches(&self, at_us: u64) -> bool {
        self.vote.is_some_and(|(bucket, torso, left, right)| {
            bucket == at_us / 1_000_000
                && self.torso == Some(torso)
                && self.left == Some(left)
                && self.right == Some(right)
        })
    }

    pub(super) fn status(&self) -> PartStatus {
        PartStatus {
            torso: self.torso,
            left: self.left,
            right: self.right,
            torso_votes: self.torso_votes.total,
            side_votes: self.torso.map_or_else(
                || {
                    self.side_votes
                        .values()
                        .fold(0u64, |sum, votes| sum.saturating_add(votes.total))
                },
                |torso| self.side_votes.get(&torso).map_or(0, |votes| votes.total),
            ),
            changes: self.changes,
        }
    }

    pub(super) fn reset(&mut self, at_us: u64) -> PartEvent {
        let changes = self.changes;
        *self = Self::default();
        self.changes = changes;
        PartEvent {
            at_us,
            kind: PartEventKind::Reset,
            status: self.status(),
        }
    }

    /// Consume the first call in each increasing integer-second bucket,
    /// including calls whose observations cannot produce a vote.
    pub(super) fn observe(
        &mut self,
        at_us: u64,
        positions: &[(u32, Vec3)],
        hmd: Option<&Reference>,
        params: &Params,
    ) -> Option<PartEvent> {
        let bucket = at_us / 1_000_000;
        if self.bucket.is_some_and(|previous| bucket <= previous) {
            return None;
        }
        self.bucket = Some(bucket);
        self.vote = None;

        let hmd = hmd.filter(|hmd| {
            hmd.id == ReferenceId::Hmd
                && hmd.valid
                && hmd.worn != Some(false)
                && finite(hmd.position)
                && hmd.at_us <= at_us
                && seconds(at_us.saturating_sub(hmd.at_us)) * 1000.0 <= params.ref_max_age_ms
        })?;
        let [a, b, c] = positions else {
            return None;
        };
        if a.0 == b.0 || a.0 == c.0 || b.0 == c.0 || !positions.iter().all(|p| finite(p.1)) {
            return None;
        }
        let yaw = ridge::horizontal(hmd)?;
        let mut by_height = [*a, *b, *c];
        by_height.sort_by(|a, b| b.1.y.total_cmp(&a.1.y).then(a.0.cmp(&b.0)));
        let [(torso, top), (a, pa), (b, pb)] = by_height;
        let gap = top.y - pa.y;
        let below = hmd.position.y - top.y;
        if !gap.is_finite()
            || !below.is_finite()
            || gap < params.part_torso_gap_m
            || below < params.part_torso_below_m
            || pa.y > params.part_foot_max_m
            || pb.y > params.part_foot_max_m
        {
            return None;
        }

        self.torso_votes.push(torso, params.part_window);
        let inverse = yaw.transpose();
        let xa = (inverse * (pa - hmd.position)).x;
        let xb = (inverse * (pb - hmd.position)).x;
        let side_gap = (xa - xb).abs();
        let level = (pa.y - pb.y).abs();
        if hmd.position.y >= params.part_side_hmd_m
            && side_gap.is_finite()
            && level.is_finite()
            && side_gap >= params.part_side_gap_m
            && level < params.part_side_level_m
        {
            let sides = if xa > xb { (b, a) } else { (a, b) };
            self.vote = Some((bucket, torso, sides.0, sides.1));
            self.side_votes
                .entry(torso)
                .or_default()
                .push(sides, params.part_window);
        }

        let before = (self.torso, self.left, self.right);
        let mut changed = false;
        if let Some(current) = self.torso {
            if let Some(torso) = self
                .torso_votes
                .recent(params.part_window, params.part_agree)
                .filter(|&torso| torso != current)
            {
                self.torso = Some(torso);
                self.left = None;
                self.right = None;
                self.sides_from_recent = true;
                changed = true;
            }
        } else {
            self.torso = self.torso_votes.initial(params);
        }

        if let Some(votes) = self.torso.and_then(|torso| self.side_votes.get(&torso)) {
            if let (Some(left), Some(right)) = (self.left, self.right) {
                if votes.recent(params.part_window, params.part_agree) == Some((right, left)) {
                    self.left = Some(right);
                    self.right = Some(left);
                    changed = true;
                }
            } else {
                let sides = if self.sides_from_recent {
                    votes.recent(params.part_votes as usize, params.part_agree)
                } else {
                    votes.initial(params)
                };
                if let Some((left, right)) = sides {
                    self.left = Some(left);
                    self.right = Some(right);
                }
            }
        }
        if before == (self.torso, self.left, self.right) {
            return None;
        }
        if changed {
            self.changes = self.changes.saturating_add(1);
        }
        Some(PartEvent {
            at_us,
            kind: if changed {
                PartEventKind::Changed
            } else {
                PartEventKind::Decided
            },
            status: self.status(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Quat;

    fn hmd(at_us: u64) -> Reference {
        Reference {
            id: ReferenceId::Hmd,
            at_us,
            position: Vec3::new(0.0, 1.7, 0.0),
            rotation: Quat::IDENTITY,
            valid: true,
            worn: Some(true),
        }
    }

    fn positions() -> [(u32, Vec3); 3] {
        [
            (1, Vec3::new(0.0, 0.9, 0.0)),
            (2, Vec3::new(-0.1, 0.1, 0.0)),
            (3, Vec3::new(0.1, 0.1, 0.0)),
        ]
    }

    fn cast(parts: &mut Parts, second: u64, positions: &[(u32, Vec3)]) -> Option<PartEvent> {
        let at_us = second * 1_000_000;
        parts.observe(at_us, positions, Some(&hmd(at_us)), &Params::default())
    }

    fn one_vote(positions: &[(u32, Vec3)], hmd: Reference) -> PartStatus {
        let mut parts = Parts::default();
        parts.observe(0, positions, Some(&hmd), &Params::default());
        parts.status()
    }

    #[test]
    fn torso_votes_use_inclusive_gap_below_and_foot_boundaries() {
        let mut p = positions();
        p[0].1.y = 0.25;
        p[1].1.y = 0.0;
        p[2].1.y = 0.0;
        assert_eq!(one_vote(&p, hmd(0)).torso_votes, 1);
        p[0].1.y = f64::from_bits(0.25f64.to_bits() - 1);
        assert_eq!(one_vote(&p, hmd(0)).torso_votes, 0);

        p[0].1.y = 0.0;
        p[1].1.y = -0.3;
        p[2].1.y = -0.3;
        let mut h = hmd(0);
        h.position.y = 0.1;
        assert_eq!(one_vote(&p, h).torso_votes, 1);
        h.position.y = f64::from_bits(0.1f64.to_bits() - 1);
        assert_eq!(one_vote(&p, h).torso_votes, 0);

        p[0].1.y = 0.9;
        p[1].1.y = 0.45;
        p[2].1.y = 0.45;
        assert_eq!(one_vote(&p, hmd(0)).torso_votes, 1);
        for foot in [1, 2] {
            let mut high = p;
            high[foot].1.y = f64::from_bits(0.45f64.to_bits() + 1);
            assert_eq!(one_vote(&high, hmd(0)).torso_votes, 0);
        }
    }

    #[test]
    fn side_votes_use_inclusive_hmd_and_gap_but_strict_level_boundary() {
        let mut p = positions();
        p[0].1.y = 0.8;
        let mut h = hmd(0);
        h.position.y = 1.0;
        assert_eq!(one_vote(&p, h).side_votes, 1);
        h.position.y = f64::from_bits(1.0f64.to_bits() - 1);
        assert_eq!(one_vote(&p, h).side_votes, 0);

        p[1].1.x = 0.0;
        p[2].1.x = 0.1;
        assert_eq!(one_vote(&p, hmd(0)).side_votes, 1);
        p[2].1.x = f64::from_bits(0.1f64.to_bits() - 1);
        assert_eq!(one_vote(&p, hmd(0)).side_votes, 0);

        p[2].1.x = 0.1;
        p[1].1.y = 0.0;
        p[2].1.y = 0.06;
        assert_eq!(one_vote(&p, hmd(0)).torso_votes, 1);
        assert_eq!(one_vote(&p, hmd(0)).side_votes, 0);
        p[2].1.y = f64::from_bits(0.06f64.to_bits() - 1);
        assert_eq!(one_vote(&p, hmd(0)).side_votes, 1);
    }

    #[test]
    fn only_the_first_call_of_an_increasing_second_can_vote_even_if_unusable() {
        let mut parts = Parts::default();
        let p = positions();
        assert!(parts.observe(0, &p, None, &Params::default()).is_none());
        parts.observe(500_000, &p, Some(&hmd(500_000)), &Params::default());
        assert_eq!(parts.status().torso_votes, 0);
        cast(&mut parts, 1, &p);
        parts.observe(1_999_999, &p, Some(&hmd(1_999_999)), &Params::default());
        cast(&mut parts, 0, &p);
        assert_eq!(parts.status().torso_votes, 1);
        parts.observe(2_000_000, &[], Some(&hmd(2_000_000)), &Params::default());
        parts.observe(2_000_001, &p, Some(&hmd(2_000_001)), &Params::default());
        assert_eq!(parts.status().torso_votes, 1);
        cast(&mut parts, 3, &p);
        assert_eq!(parts.status().torso_votes, 2);
    }

    #[test]
    fn ten_votes_with_nine_agreeing_decide_but_nine_with_eight_do_not() {
        let p = positions();
        let mut other = p;
        other[0].1 = p[1].1;
        other[1].1 = p[0].1;
        let mut parts = Parts::default();
        for second in 0..8 {
            cast(&mut parts, second, &p);
        }
        cast(&mut parts, 8, &other);
        assert_eq!(parts.status().torso, None);
        let event = cast(&mut parts, 9, &p).unwrap();
        assert_eq!(event.kind, PartEventKind::Decided);
        assert_eq!(event.status.torso, Some(1));
        assert_eq!(event.status.left, None);
        cast(&mut parts, 10, &p);
        assert_eq!(parts.status().left, Some(2));
        assert_eq!(parts.status().right, Some(3));
    }

    #[test]
    fn torso_only_decision_precedes_later_side_decision() {
        let mut p = positions();
        p[2].1.y += 0.1;
        let mut parts = Parts::default();
        for second in 0..10 {
            cast(&mut parts, second, &p);
        }
        assert_eq!(parts.status().torso, Some(1));
        assert_eq!((parts.status().left, parts.status().right), (None, None));
        assert_eq!(parts.status().side_votes, 0);
        for second in 10..20 {
            cast(&mut parts, second, &positions());
        }
        assert_eq!(
            (parts.status().left, parts.status().right),
            (Some(2), Some(3))
        );
        assert_eq!(parts.status().changes, 0);
    }

    #[test]
    fn sides_need_fifty_four_of_sixty_recent_votes_to_reverse() {
        let p = positions();
        let mut reversed = p;
        reversed[1].1.x = p[2].1.x;
        reversed[2].1.x = p[1].1.x;
        let mut parts = Parts::default();
        for second in 0..60 {
            cast(&mut parts, second, &p);
        }
        for second in 60..113 {
            cast(&mut parts, second, &reversed);
        }
        assert_eq!(
            (parts.status().left, parts.status().right),
            (Some(2), Some(3))
        );
        let event = cast(&mut parts, 113, &reversed).unwrap();
        assert_eq!(event.kind, PartEventKind::Changed);
        assert_eq!((event.status.left, event.status.right), (Some(3), Some(2)));
        assert_eq!(event.status.changes, 1);
    }

    #[test]
    fn torso_reassignment_redecides_sides_from_recent_torso_tagged_votes() {
        let p = positions();
        let mut other = p;
        other[0].1 = p[1].1;
        other[1].1 = p[0].1;
        let mut parts = Parts::default();
        for second in 0..60 {
            cast(&mut parts, second, &p);
        }
        for second in 60..113 {
            cast(&mut parts, second, &other);
        }
        assert_eq!(parts.status().torso, Some(1));
        let event = cast(&mut parts, 113, &other).unwrap();
        assert_eq!(event.kind, PartEventKind::Changed);
        assert_eq!(event.status.torso, Some(2));
        assert_eq!((event.status.left, event.status.right), (Some(1), Some(3)));
        assert_eq!(event.status.changes, 1);
    }

    #[test]
    fn reassignment_without_eligible_sides_remains_torso_only_until_enough_votes() {
        let p = positions();
        let mut other = p;
        other[0].1 = p[1].1;
        other[1].1 = p[0].1;
        other[2].1.y += 0.1;
        let mut parts = Parts::default();
        for second in 0..60 {
            cast(&mut parts, second, &p);
        }
        for second in 60..114 {
            cast(&mut parts, second, &other);
        }
        assert_eq!(parts.status().torso, Some(2));
        assert_eq!((parts.status().left, parts.status().right), (None, None));
        other[2].1.y = p[2].1.y;
        for second in 114..124 {
            cast(&mut parts, second, &other);
        }
        assert_eq!(
            (parts.status().left, parts.status().right),
            (Some(1), Some(3))
        );
        assert_eq!(parts.status().changes, 1);
    }

    #[test]
    fn right_is_the_larger_hmd_frame_x_after_a_world_yaw() {
        let yaw = Quat::yaw(1.2);
        let translation = Vec3::new(2.0, 0.0, -3.0);
        let p = positions().map(|(id, p)| (id, yaw.rotate(p) + translation));
        let mut parts = Parts::default();
        for second in 0..10 {
            let at_us = second * 1_000_000;
            let mut h = hmd(at_us);
            h.rotation = yaw;
            h.position = yaw.rotate(h.position) + translation;
            parts.observe(at_us, &p, Some(&h), &Params::default());
        }
        assert_eq!(
            (
                parts.status().torso,
                parts.status().left,
                parts.status().right
            ),
            (Some(1), Some(2), Some(3))
        );
    }

    #[test]
    fn reset_clears_votes_labels_and_bucket_but_keeps_cumulative_change_count() {
        let mut parts = Parts::default();
        for second in 0..10 {
            cast(&mut parts, second, &positions());
        }
        parts.changes = 2;
        let event = parts.reset(10_000_000);
        assert_eq!(event.kind, PartEventKind::Reset);
        assert_eq!(
            event.status,
            PartStatus {
                changes: 2,
                ..PartStatus::default()
            }
        );
        cast(&mut parts, 0, &positions());
        assert_eq!(parts.status().torso_votes, 1);
    }

    #[test]
    fn unavailable_duplicate_nonfinite_stale_and_unworn_inputs_never_vote() {
        let p = positions();
        assert_eq!(one_vote(&p[..2], hmd(0)).torso_votes, 0);
        let four = [p[0], p[1], p[2], (4, Vec3::ZERO)];
        assert_eq!(one_vote(&four, hmd(0)).torso_votes, 0);
        let duplicate = [p[0], p[0], p[2]];
        assert_eq!(one_vote(&duplicate, hmd(0)).torso_votes, 0);
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut invalid = p;
            invalid[1].1.x = bad;
            assert_eq!(one_vote(&invalid, hmd(0)).torso_votes, 0);
            let mut h = hmd(0);
            h.rotation.x = bad;
            assert_eq!(one_vote(&p, h).torso_votes, 0);
        }
        let mut unworn = hmd(0);
        unworn.worn = Some(false);
        assert_eq!(one_vote(&p, unworn).torso_votes, 0);
        let mut parts = Parts::default();
        parts.observe(1_000_000, &p, Some(&hmd(0)), &Params::default());
        assert_eq!(parts.status().torso_votes, 0);
        let mut unknown = hmd(0);
        unknown.id = ReferenceId::Vr(999);
        assert_eq!(one_vote(&p, unknown).torso_votes, 0);
    }
}
