use super::{Cm, CrossValidation, CvFold, Distribution, Group, NightScore};

/// Select using only the other nights. Missing horizon scores cannot be
/// treated as zero, and the held-out value never affects candidate selection.
pub(super) fn cross_validate(
    scores: &[NightScore],
    names: &[String],
    groups: &[Group],
    recordings: usize,
) -> CrossValidation {
    let score = |night: usize, name: &str| {
        scores
            .iter()
            .find(|s| s.night == night && s.variant == name)
    };
    let mut folds = Vec::new();
    let mut differences = Vec::new();
    for night in 1..=recordings {
        let mut choice: Option<(&String, f64)> = None;
        for name in names {
            let training = (1..=recordings)
                .filter(|n| *n != night)
                .map(|n| score(n, name)?.m_cm.0.filter(|m| m.is_finite()))
                .collect::<Option<Vec<_>>>();
            let Some(training) = training else { continue };
            let total: f64 = training.into_iter().sum();
            if total.is_finite() && choice.is_none_or(|(_, best)| total < best) {
                choice = Some((name, total));
            }
        }
        let baseline = names.first().and_then(|name| score(night, name));
        let baseline_m = baseline.and_then(|s| s.m_cm.0).filter(|m| m.is_finite());
        let selected = choice.map(|(name, _)| name);
        let selected_m = selected
            .and_then(|name| score(night, name))
            .and_then(|s| s.m_cm.0)
            .filter(|m| m.is_finite());
        if let Some((value, base)) = selected_m.zip(baseline_m) {
            differences.push(value - base);
        }
        folds.push(CvFold {
            night,
            selected: selected.cloned(),
            m_cm: Cm(selected_m),
            baseline_m_cm: Cm(baseline_m),
            hold_m_cm: Cm(baseline.and_then(|s| s.hold_m_cm.0)),
            trackers: groups
                .iter()
                .filter(|g| {
                    !g.hold
                        && g.night == Some(night)
                        && selected.is_some_and(|s| g.variant == *s)
                        && g.tracker != "all"
                })
                .cloned()
                .collect(),
        });
    }
    CrossValidation {
        complete_nights: differences.len() as u64,
        improved_nights: differences.iter().filter(|d| **d < 0.0).count() as u64,
        delta_median_cm: Cm(Distribution::from_values(differences).median),
        folds,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scores(values: &[[f64; 2]]) -> Vec<NightScore> {
        values
            .iter()
            .enumerate()
            .flat_map(|(night, values)| {
                values
                    .iter()
                    .enumerate()
                    .map(move |(variant, value)| NightScore {
                        night: night + 1,
                        variant: ["first", "second"][variant].to_owned(),
                        m_cm: Cm(Some(*value)),
                        hold_m_cm: Cm(Some(10.0 + night as f64)),
                    })
            })
            .collect()
    }

    fn names() -> Vec<String> {
        vec!["first".to_owned(), "second".to_owned()]
    }

    #[test]
    fn manual_leave_one_night_out_uses_training_sum_and_input_order_ties() {
        // Night 1: training sums 7 vs 7 -> first. Night 2: 6 vs 3 ->
        // second. Night 3: 3 vs 10 -> first. Held-out deltas: 0, 5, 0.
        let result = cross_validate(
            &scores(&[[1.0, 3.0], [2.0, 7.0], [5.0, 0.0]]),
            &names(),
            &[],
            3,
        );
        assert_eq!(
            result
                .folds
                .iter()
                .map(|f| f.selected.as_deref())
                .collect::<Vec<_>>(),
            vec![Some("first"), Some("second"), Some("first")]
        );
        assert_eq!(
            result.folds.iter().map(|f| f.m_cm.0).collect::<Vec<_>>(),
            vec![Some(1.0), Some(7.0), Some(5.0)]
        );
        assert_eq!(
            result
                .folds
                .iter()
                .map(|f| f.baseline_m_cm.0)
                .collect::<Vec<_>>(),
            vec![Some(1.0), Some(2.0), Some(5.0)]
        );
        assert_eq!(result.complete_nights, 3);
        assert_eq!(result.improved_nights, 0);
        assert_eq!(result.delta_median_cm.0, Some(0.0));
    }

    #[test]
    fn held_out_night_cannot_change_its_selected_variant() {
        let mut values = scores(&[[1.0, 3.0], [2.0, 7.0], [5.0, 0.0]]);
        let before = cross_validate(&values, &names(), &[], 3);
        values[0].m_cm = Cm(Some(5000.0));
        values[1].m_cm = Cm(Some(0.0));
        let after = cross_validate(&values, &names(), &[], 3);
        assert_eq!(before.folds[0].selected, after.folds[0].selected);
        assert_eq!(after.folds[0].m_cm.0, Some(5000.0));
    }

    #[test]
    fn missing_training_nights_are_not_zero_and_missing_validation_is_not_complete() {
        let mut values = scores(&[[1.0, 3.0], [2.0, 7.0], [5.0, 0.0]]);
        values[0].m_cm = Cm(None);
        values[1].m_cm = Cm(None);
        let result = cross_validate(&values, &names(), &[], 3);
        assert_eq!(result.folds[0].selected.as_deref(), Some("first"));
        assert_eq!(result.folds[0].m_cm.0, None);
        assert!(result.folds[1..].iter().all(|f| f.selected.is_none()));
        assert_eq!(result.complete_nights, 0);
        assert_eq!(result.delta_median_cm.0, None);
    }

    #[test]
    fn improvement_summary_uses_held_out_differences_and_variant_order_breaks_ties() {
        let result = cross_validate(
            &scores(&[[10.0, 8.0], [10.0, 5.0], [10.0, 6.0]]),
            &names(),
            &[],
            3,
        );
        assert_eq!(result.improved_nights, 3);
        assert_eq!(result.delta_median_cm.0, Some(-4.0));
        let reversed = vec!["second".to_owned(), "first".to_owned()];
        let tied = cross_validate(&scores(&[[1.0, 1.0]; 3]), &reversed, &[], 3);
        assert!(
            tied.folds
                .iter()
                .all(|f| f.selected.as_deref() == Some("second"))
        );
    }
}
