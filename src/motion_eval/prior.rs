//! Previous-night inputs stay in memory and never use the runtime prior file.

use openut_space::estimate::{Method, Part, PriorSnapshot, SubsetPrior};

use super::{Options, PriorMode, Variant, replay};
use crate::motion_record::ReadError;

#[cfg(test)]
pub(super) fn recordings(
    options: &Options,
    variant: &Variant,
) -> Result<Vec<PriorSnapshot>, ReadError> {
    if variant.method != Method::Ridge || variant.params.prior == 0.0 {
        return Ok(vec![PriorSnapshot::default(); options.paths.len()]);
    }
    let nights: Vec<_> = (0..options.paths.len()).collect();
    super::parallel::map_ordered(&nights, options.jobs, |&night| {
        replay::record_prior(
            &options.paths[night],
            &super::refit::for_night(options, night),
            variant,
        )
    })
}

/// The snapshot of each night for every variant; `None` without `--prior`.
pub(super) fn nights(
    options: &Options,
    variants: &[Variant],
) -> Result<Vec<Option<Vec<PriorSnapshot>>>, ReadError> {
    let Some(mode) = options.prior else {
        return Ok(vec![None; variants.len()]);
    };
    let tasks: Vec<_> = variants
        .iter()
        .flat_map(|variant| (0..options.paths.len()).map(move |night| (variant, night)))
        .collect();
    let records = super::parallel::map_ordered(&tasks, options.jobs, |&(variant, night)| {
        if variant.method != Method::Ridge || variant.params.prior == 0.0 {
            Ok(PriorSnapshot::default())
        } else {
            replay::record_prior(
                &options.paths[night],
                &super::refit::for_night(options, night),
                variant,
            )
        }
    })?;
    let mut records = records.into_iter();
    Ok(variants
        .iter()
        .map(|_| {
            let nights: Vec<_> = records.by_ref().take(options.paths.len()).collect();
            Some(inputs(&nights, mode, options.prior_swap))
        })
        .collect())
}

/// Resolve each anatomical part independently, just as a runtime save preserves
/// an older part when the latest night has too few samples for that part.
pub(super) fn inputs(
    recordings: &[PriorSnapshot],
    mode: PriorMode,
    swap: bool,
) -> Vec<PriorSnapshot> {
    (0..recordings.len())
        .map(|night| {
            let mut snapshot = PriorSnapshot::default();
            for part in [Part::Torso, Part::Left, Part::Right] {
                let previous = (0..night).rev();
                let future = (night + 1..recordings.len()).rev();
                let source = previous
                    .chain(future.filter(|_| mode == PriorMode::Cyclic))
                    .find_map(|index| recordings[index].parts.iter().find(|p| p.part == part));
                if let Some(source) = source {
                    snapshot.parts.push(source.clone());
                }
            }
            if swap {
                swap_feet(&mut snapshot);
            }
            snapshot
        })
        .collect()
}

fn swapped(part: Part) -> Part {
    match part {
        Part::Torso => Part::Torso,
        Part::Left => Part::Right,
        Part::Right => Part::Left,
    }
}

fn swap_subset(subset: &mut SubsetPrior) {
    if let Some(fit) = &mut subset.fit {
        for (part, _) in &mut fit.references {
            *part = swapped(*part);
        }
        fit.references.sort_by_key(|(part, _)| *part);
        for (part, _) in &mut fit.context {
            *part = swapped(*part);
        }
        fit.context.sort_by_key(|(part, _)| *part);
    }
    let mut references: Vec<_> = subset
        .references
        .iter()
        .enumerate()
        .map(|(index, part)| (swapped(*part), index))
        .collect();
    references.sort_unstable();
    let mut permutation: Vec<_> = (0..20).collect();
    for (_, index) in &references {
        permutation.extend(20 + 12 * index..20 + 12 * (index + 1));
    }
    permutation.extend(20 + 12 * references.len()..subset.dimension());
    let packed = |i: usize, j: usize| i.max(j) * (i.max(j) + 1) / 2 + i.min(j);
    let mut gram = Vec::with_capacity(subset.gram.len());
    for (i, &a) in permutation.iter().enumerate() {
        for &b in &permutation[..=i] {
            gram.push(subset.gram[packed(a, b)]);
        }
    }
    subset.gram = gram;
    subset.rhs = permutation.iter().map(|&i| subset.rhs[i]).collect();
    subset.min = permutation.iter().map(|&i| subset.min[i]).collect();
    subset.max = permutation.iter().map(|&i| subset.max[i]).collect();
    subset.references = references.into_iter().map(|(part, _)| part).collect();
}

fn swap_feet(snapshot: &mut PriorSnapshot) {
    for part in &mut snapshot.parts {
        part.part = swapped(part.part);
        for subset in &mut part.subsets {
            swap_subset(subset);
        }
        part.subsets
            .sort_by(|a, b| (&a.references, a.hip).cmp(&(&b.references, b.hip)));
    }
    snapshot.parts.sort_by_key(|part| part.part);
}
