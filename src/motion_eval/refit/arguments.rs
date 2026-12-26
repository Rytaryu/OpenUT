//! Global arguments for variant-independent synthetic tracker refits.

use openut_space::estimate::Part;
use openut_space::{Quat, Vec3};

use super::Spec;

pub(crate) const ERROR: &str = "--refit の夜、秒、部位、位置のずれ、回転角を確認できませんでした。openut motion eval --help で指定方法を確認してください。";

fn finite(value: &str) -> Option<f64> {
    value.parse().ok().filter(|value: &f64| value.is_finite())
}

fn triple(value: &str) -> Option<[f64; 3]> {
    let mut fields = value.split('/');
    let result = [
        finite(fields.next()?)?,
        finite(fields.next()?)?,
        finite(fields.next()?)?,
    ];
    fields.next().is_none().then_some(result)
}

pub(crate) fn parse(value: &str) -> Result<Spec, String> {
    let error = || ERROR.to_owned();
    let mut fields = value.split(':');
    let night = fields
        .next()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|night| *night > 0)
        .ok_or_else(error)?;
    let seconds = fields
        .next()
        .and_then(finite)
        .filter(|seconds| *seconds >= 0.0)
        .ok_or_else(error)?;
    let at_us = (seconds * 1_000_000.0).round();
    // u64::MAX rounds to 2^64 as an f64. The strict bound rejects that
    // unrepresentable instant instead of relying on a saturating cast.
    if !at_us.is_finite() || !(0.0..u64::MAX as f64).contains(&at_us) {
        return Err(error());
    }
    let part = match fields.next() {
        Some("torso") => Part::Torso,
        Some("left") => Part::Left,
        Some("right") => Part::Right,
        _ => return Err(error()),
    };
    let [dx, dy, dz] = fields.next().and_then(triple).ok_or_else(error)?;
    let [rx, ry, rz] = fields.next().and_then(triple).ok_or_else(error)?;
    if fields.next().is_some() {
        return Err(error());
    }
    let (sx, cx) = (rx.to_radians() * 0.5).sin_cos();
    let (sy, cy) = (ry.to_radians() * 0.5).sin_cos();
    let (sz, cz) = (rz.to_radians() * 0.5).sin_cos();
    let rotation =
        (Quat::new(cz, 0.0, 0.0, sz) * Quat::new(cy, 0.0, sy, 0.0) * Quat::new(cx, sx, 0.0, 0.0))
            .normalized()
            .ok_or_else(error)?;
    Ok(Spec {
        night,
        at_us: at_us as u64,
        part,
        offset_m: Vec3::new(dx / 100.0, dy / 100.0, dz / 100.0),
        rotation,
    })
}

#[cfg(test)]
mod tests;
