//! Joint similarity/body-origin fit, with scale and rotation eliminated before
//! testing whether the body offset can be distinguished from spatial motion.

use super::{OriginFailure, Quat, Transform, Vec3, symmetric_eigen};

#[cfg(test)]
#[path = "origin_tests.rs"]
mod tests;

type Matrix = [[f64; 3]; 3];
const MIN_INFORMATION: f64 = 0.02;

pub(super) struct Fit {
    pub rotation: Quat,
    pub scale: f64,
    pub translation: Vec3,
    pub offset: Vec3,
    pub residual: f64,
    pub error: f64,
    #[cfg(test)]
    iterations: usize,
    #[cfg(test)]
    squares: Vec<f64>,
}

struct Centered {
    x: Vec3,
    y: Vec3,
    q: Matrix,
}

struct Moments {
    kappa: f64,
    beta: Vec3,
    phi_inverse: Matrix,
    psi: Matrix,
    schur: Matrix,
    lambda_s: f64,
    lambda_g: f64,
    gs: f64,
    gphi: Vec3,
    gd: Vec3,
}

#[derive(Clone, Copy)]
struct Step {
    scale: f64,
    rotation: Vec3,
    offset: Vec3,
}

fn array(v: Vec3) -> [f64; 3] {
    [v.x, v.y, v.z]
}

fn vector(v: [f64; 3]) -> Vec3 {
    Vec3::new(v[0], v[1], v[2])
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    Vec3::new(
        a.y * b.z - a.z * b.y,
        a.z * b.x - a.x * b.z,
        a.x * b.y - a.y * b.x,
    )
}

fn multiply(a: Matrix, v: Vec3) -> Vec3 {
    vector(a.map(|row| vector(row).dot(v)))
}

fn transpose(a: Matrix) -> Matrix {
    std::array::from_fn(|i| std::array::from_fn(|j| a[j][i]))
}

fn product(a: Matrix, b: Matrix) -> Matrix {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}

fn symmetric(a: Matrix) -> Matrix {
    std::array::from_fn(|i| std::array::from_fn(|j| (a[i][j] + a[j][i]) * 0.5))
}

fn inverse(a: Matrix) -> Option<Matrix> {
    let (values, vectors) = symmetric_eigen(symmetric(a))?;
    let largest = values.into_iter().fold(0.0_f64, f64::max);
    if values.iter().any(|v| *v <= largest * 1e-12 || *v <= 0.0) {
        return None;
    }
    Some(std::array::from_fn(|i| {
        std::array::from_fn(|j| {
            (0..3)
                .map(|k| vectors[i][k] * vectors[j][k] / values[k])
                .sum()
        })
    }))
}

fn minimum(a: Matrix) -> Option<f64> {
    symmetric_eigen(symmetric(a))
        .map(|(values, _)| values.into_iter().fold(f64::INFINITY, f64::min))
}

fn exponential(v: Vec3) -> Quat {
    let angle = v.norm();
    let factor = if angle < 1e-12 {
        0.5
    } else {
        (angle * 0.5).sin() / angle
    };
    Quat::new(
        (angle * 0.5).cos(),
        v.x * factor,
        v.y * factor,
        v.z * factor,
    )
}

fn moments(points: &[Centered], rotation: Quat, scale: f64, offset: Vec3) -> Option<Moments> {
    let mut kappa = 0.0;
    let mut beta = Vec3::ZERO;
    let mut phi = [[0.0; 3]; 3];
    let mut psi = [[0.0; 3]; 3];
    let mut gamma = [[0.0; 3]; 3];
    let mut gs = 0.0;
    let mut gphi = Vec3::ZERO;
    let mut gd = Vec3::ZERO;
    for point in points {
        let u = rotation.rotate(point.x) * scale;
        let r = u + multiply(point.q, offset) - point.y;
        let v = array(u);
        let energy = u.dot(u);
        kappa += energy;
        beta = beta + multiply(transpose(point.q), u);
        let skew = [[0.0, -u.z, u.y], [u.z, 0.0, -u.x], [-u.y, u.x, 0.0]];
        let cross_q = product(skew, point.q);
        let gram_q = product(transpose(point.q), point.q);
        for i in 0..3 {
            for j in 0..3 {
                phi[i][j] += if i == j { energy } else { 0.0 } - v[i] * v[j];
                psi[i][j] += cross_q[i][j];
                gamma[i][j] += gram_q[i][j];
            }
        }
        gs += u.dot(r);
        gphi = gphi + cross(u, r);
        gd = gd + multiply(transpose(point.q), r);
    }
    if !kappa.is_finite() || kappa <= 1e-15 {
        return None;
    }
    let phi_inverse = inverse(phi)?;
    let rotation_term = product(product(transpose(psi), phi_inverse), psi);
    let bv = array(beta);
    let n = points.len() as f64;
    let schur = symmetric(std::array::from_fn(|i| {
        std::array::from_fn(|j| (gamma[i][j] - bv[i] * bv[j] / kappa - rotation_term[i][j]) / n)
    }));
    Some(Moments {
        kappa,
        beta,
        phi_inverse,
        psi,
        schur,
        lambda_s: minimum(schur)?,
        lambda_g: minimum(gamma.map(|row| row.map(|v| v / n)))?,
        gs,
        gphi,
        gd,
    })
}

impl Moments {
    fn identifiable(&self) -> Result<(), OriginFailure> {
        if self.lambda_g < MIN_INFORMATION {
            Err(OriginFailure::InsufficientOrientation)
        } else if self.lambda_s < MIN_INFORMATION {
            Err(OriginFailure::CoupledMotion)
        } else {
            Ok(())
        }
    }

    fn step(&self, n: usize) -> Option<Step> {
        let reduced_gradient = self.gd
            - self.beta * (self.gs / self.kappa)
            - multiply(transpose(self.psi), multiply(self.phi_inverse, self.gphi));
        let offset = multiply(inverse(self.schur)?, reduced_gradient) * (-1.0 / n as f64);
        Some(Step {
            scale: -(self.gs + self.beta.dot(offset)) / self.kappa,
            rotation: multiply(self.phi_inverse, self.gphi + multiply(self.psi, offset)) * -1.0,
            offset,
        })
    }
}

fn square(points: &[Centered], rotation: Quat, scale: f64, offset: Vec3) -> f64 {
    points
        .iter()
        .map(|p| {
            let residual = rotation.rotate(p.x) * scale + multiply(p.q, offset) - p.y;
            residual.dot(residual)
        })
        .sum()
}

pub(super) fn fit(
    pairs: &[(Vec3, Vec3, Quat)],
    initial: &Transform,
    limit: usize,
) -> Result<Fit, OriginFailure> {
    if initial.stats.rotation_deg.is_none() {
        return Err(OriginFailure::OneDirection);
    }
    let n = pairs.len() as f64;
    let mx = pairs.iter().fold(Vec3::ZERO, |sum, p| sum + p.0) * n.recip();
    let my = pairs.iter().fold(Vec3::ZERO, |sum, p| sum + p.1) * n.recip();
    let mut mq = [[0.0; 3]; 3];
    for (_, _, q) in pairs {
        let matrix = q.to_matrix().rows;
        for i in 0..3 {
            for j in 0..3 {
                mq[i][j] += matrix[i][j] / n;
            }
        }
    }
    let points: Vec<_> = pairs
        .iter()
        .map(|&(x, y, q)| {
            let matrix = q.to_matrix().rows;
            Centered {
                x: x - mx,
                y: y - my,
                q: std::array::from_fn(|i| std::array::from_fn(|j| matrix[i][j] - mq[i][j])),
            }
        })
        .collect();
    let (mut rotation, mut scale, mut offset) = (initial.rotation, initial.scale, Vec3::ZERO);
    let failure = OriginFailure::Nonconvergent;
    let initial_moments = moments(&points, rotation, scale, offset).ok_or(failure)?;
    initial_moments.identifiable()?;
    let mut previous_square = square(&points, rotation, scale, offset);
    #[cfg(test)]
    let mut squares = vec![previous_square];
    for _iteration in 0..limit.min(20) {
        let information = moments(&points, rotation, scale, offset).ok_or(failure)?;
        let step = information.step(pairs.len()).ok_or(failure)?;
        let mut accepted = None;
        for halving in 0..=5 {
            let factor = 0.5_f64.powi(halving);
            let next_scale = scale * (1.0 + factor * step.scale);
            let next_rotation = (exponential(step.rotation * factor) * rotation)
                .normalized()
                .ok_or(failure)?;
            let next_offset = offset + step.offset * factor;
            if next_scale <= 0.0 || !next_scale.is_finite() {
                continue;
            }
            let next_square = square(&points, next_rotation, next_scale, next_offset);
            if next_square.is_finite() && next_square <= previous_square {
                accepted = Some((next_rotation, next_scale, next_offset, next_square, factor));
                break;
            }
        }
        let (next_rotation, next_scale, next_offset, next_square, factor) =
            accepted.ok_or(failure)?;
        rotation = next_rotation;
        scale = next_scale;
        offset = next_offset;
        previous_square = next_square;
        #[cfg(test)]
        squares.push(next_square);
        if step.offset.norm() * factor < 1e-5
            && step.rotation.norm() * factor < 1e-6
            && step.scale.abs() * factor < 1e-6
        {
            let information = moments(&points, rotation, scale, offset).ok_or(failure)?;
            information.identifiable()?;
            let residual = (next_square / n).sqrt();
            return Ok(Fit {
                rotation,
                scale,
                offset,
                translation: my - rotation.rotate(mx) * scale - multiply(mq, offset),
                residual,
                error: residual / information.lambda_s.sqrt(),
                #[cfg(test)]
                iterations: _iteration + 1,
                #[cfg(test)]
                squares,
            });
        }
    }
    Err(failure)
}

#[cfg(test)]
mod oracle_tests {
    use super::{Centered, Quat, Vec3, moments};

    /// Independent partial-pivot elimination, including the translation block.
    /// This deliberately does not use the fit's eigenvalue/matrix helpers.
    fn solve<const N: usize>(mut a: [[f64; N]; N], mut b: [f64; N]) -> [f64; N] {
        for column in 0..N {
            let pivot = (column..N)
                .max_by(|&i, &j| a[i][column].abs().total_cmp(&a[j][column].abs()))
                .unwrap();
            assert!(a[pivot][column].abs() > 1e-13);
            a.swap(column, pivot);
            b.swap(column, pivot);
            for row in column + 1..N {
                let factor = a[row][column] / a[column][column];
                for j in column + 1..N {
                    a[row][j] -= factor * a[column][j];
                }
                a[row][column] = 0.0;
                b[row] -= factor * b[column];
            }
        }
        let mut x = [0.0; N];
        for row in (0..N).rev() {
            let remaining = (row + 1..N).map(|j| a[row][j] * x[j]).sum::<f64>();
            x[row] = (b[row] - remaining) / a[row][row];
        }
        x
    }

    fn components(v: Vec3) -> [f64; 3] {
        [v.x, v.y, v.z]
    }

    fn rx(angle: f64) -> Quat {
        let (s, c) = (angle * 0.5).sin_cos();
        Quat::new(c, s, 0.0, 0.0)
    }

    fn rz(angle: f64) -> Quat {
        let (s, c) = (angle * 0.5).sin_cos();
        Quat::new(c, 0.0, 0.0, s)
    }

    fn assert_relative(actual: &[f64], expected: &[f64]) {
        assert_eq!(actual.len(), expected.len());
        let error = actual
            .iter()
            .zip(expected)
            .map(|(a, e)| (a - e).powi(2))
            .sum::<f64>()
            .sqrt();
        let norm = expected.iter().map(|v| v * v).sum::<f64>().sqrt();
        assert!(norm > 1e-8);
        assert!(error <= norm * 1e-9, "relative error {}", error / norm);
    }

    #[test]
    fn schur_and_joint_step_match_independent_ten_unknown_normal_equations() {
        let rotation = rz(-0.13) * Quat::yaw(0.21) * rx(-0.08);
        let scale = 0.973;
        let translation = Vec3::new(0.18, -0.27, 0.41);
        let offset = Vec3::new(0.014, -0.009, 0.021);
        let true_rotation = rz(-0.09) * Quat::yaw(0.16) * rx(-0.035);
        let true_offset = Vec3::new(-0.017, 0.012, -0.024);
        let basis = [
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
        ];
        let pairs: Vec<_> = (0..257)
            .map(|i| {
                let t = i as f64 * 0.079;
                let x = Vec3::new(
                    0.7 + 0.31 * (0.37 * t).sin(),
                    -0.4 + 0.22 * (0.51 * t + 0.3).cos(),
                    0.9 + 0.29 * (0.28 * t - 0.2).sin(),
                );
                let q = rz(0.4 * (0.91 * t).cos())
                    * Quat::yaw(0.8 * (0.73 * t + 0.4).sin())
                    * rx(0.9 * (1.3 * t).sin());
                let noise = Vec3::new(
                    0.0004 * (2.7 * t).sin(),
                    0.0003 * (1.9 * t + 0.5).cos(),
                    0.0002 * (3.1 * t - 0.4).sin(),
                );
                let y = true_rotation.rotate(x) * 1.037
                    + Vec3::new(-0.31, 0.23, -0.19)
                    + q.rotate(true_offset)
                    + noise;
                // Construct Q from how it acts on basis vectors, independently
                // of the production conversion to a matrix.
                let columns = basis.map(|e| components(q.rotate(e)));
                let q: [[f64; 3]; 3] =
                    std::array::from_fn(|row| std::array::from_fn(|column| columns[column][row]));
                (x, y, q)
            })
            .collect();
        let n = pairs.len() as f64;
        let mx = pairs.iter().fold(Vec3::ZERO, |sum, p| sum + p.0) * n.recip();
        let my = pairs.iter().fold(Vec3::ZERO, |sum, p| sum + p.1) * n.recip();
        let mq: [[f64; 3]; 3] = std::array::from_fn(|row| {
            std::array::from_fn(|column| pairs.iter().map(|p| p.2[row][column]).sum::<f64>() / n)
        });
        let centered: Vec<_> = pairs
            .iter()
            .map(|(x, y, q)| Centered {
                x: *x - mx,
                y: *y - my,
                q: std::array::from_fn(|row| {
                    std::array::from_fn(|column| q[row][column] - mq[row][column])
                }),
            })
            .collect();
        let mut normal = [[0.0; 10]; 10];
        let mut gradient = [0.0; 10];
        for (x, y, q) in &pairs {
            let u = rotation.rotate(*x) * scale;
            let [ux, uy, uz] = components(u);
            let body = components(offset);
            let correction = Vec3::new(
                (0..3).map(|j| q[0][j] * body[j]).sum(),
                (0..3).map(|j| q[1][j] * body[j]).sum(),
                (0..3).map(|j| q[2][j] * body[j]).sum(),
            );
            let residual = components(u + translation + correction - *y);
            // d(Rp)/dphi_j = e_j × Rp for a rotation applied on the left.
            let jacobian = [
                [1.0, 0.0, 0.0, ux, 0.0, uz, -uy, q[0][0], q[0][1], q[0][2]],
                [0.0, 1.0, 0.0, uy, -uz, 0.0, ux, q[1][0], q[1][1], q[1][2]],
                [0.0, 0.0, 1.0, uz, uy, -ux, 0.0, q[2][0], q[2][1], q[2][2]],
            ];
            for axis in 0..3 {
                for i in 0..10 {
                    gradient[i] += jacobian[axis][i] * residual[axis];
                    for j in 0..10 {
                        normal[i][j] += jacobian[axis][i] * jacobian[axis][j];
                    }
                }
            }
        }
        let full_step = solve(normal, gradient.map(|v| -v));
        let spatial: [[f64; 7]; 7] = std::array::from_fn(|i| std::array::from_fn(|j| normal[i][j]));
        // Eliminate all seven nuisance unknowns directly, without centering or
        // assuming that any block is diagonal/orthogonal.
        let eliminated: [[f64; 7]; 3] = std::array::from_fn(|column| {
            solve(spatial, std::array::from_fn(|i| normal[i][7 + column]))
        });
        let schur: [[f64; 3]; 3] = std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                (normal[7 + i][7 + j]
                    - (0..7)
                        .map(|k| normal[7 + i][k] * eliminated[j][k])
                        .sum::<f64>())
                    / n
            })
        });
        let actual = moments(&centered, rotation, scale, offset).unwrap();
        assert_relative(
            &actual.schur.into_iter().flatten().collect::<Vec<_>>(),
            &schur.into_iter().flatten().collect::<Vec<_>>(),
        );
        let reduced_step = actual.step(pairs.len()).unwrap();
        assert_relative(&[reduced_step.scale], &full_step[3..4]);
        assert_relative(&components(reduced_step.rotation), &full_step[4..7]);
        assert_relative(&components(reduced_step.offset), &full_step[7..10]);
    }
}
