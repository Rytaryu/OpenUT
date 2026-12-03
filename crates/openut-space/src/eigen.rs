//! Small real symmetric eigensystems used by spatial fits.

/// Returns eigenvalues and orthonormal eigenvectors (stored as columns).
/// Rejects empty, nonsymmetric, nonfinite, or nonconvergent input.
pub fn symmetric_eigen<const N: usize>(
    mut matrix: [[f64; N]; N],
) -> Option<([f64; N], [[f64; N]; N])> {
    if N == 0
        || !matrix.iter().flatten().all(|value| value.is_finite())
        || (0..N).any(|i| (0..i).any(|j| matrix[i][j] != matrix[j][i]))
    {
        return None;
    }
    let scale = matrix.iter().flatten().map(|v| v.abs()).fold(0.0, f64::max);
    let mut vectors = [[0.0; N]; N];
    for (i, row) in vectors.iter_mut().enumerate() {
        row[i] = 1.0;
    }
    for _ in 0..100 {
        let mut p = 0;
        let mut q = 0;
        let mut largest = 0.0;
        for (i, row) in matrix.iter().enumerate() {
            for (j, value) in row.iter().enumerate().skip(i + 1) {
                if value.abs() > largest {
                    largest = value.abs();
                    p = i;
                    q = j;
                }
            }
        }
        if largest <= scale * 1e-14 {
            let values = std::array::from_fn(|i| matrix[i][i]);
            return values
                .iter()
                .chain(vectors.iter().flatten())
                .all(|v| v.is_finite())
                .then_some((values, vectors));
        }
        let angle = 0.5 * (2.0 * matrix[p][q]).atan2(matrix[q][q] - matrix[p][p]);
        let (s, c) = angle.sin_cos();
        let (app, aqq, apq) = (matrix[p][p], matrix[q][q], matrix[p][q]);
        for k in 0..N {
            if k != p && k != q {
                let (akp, akq) = (matrix[k][p], matrix[k][q]);
                matrix[k][p] = c * akp - s * akq;
                matrix[p][k] = matrix[k][p];
                matrix[k][q] = s * akp + c * akq;
                matrix[q][k] = matrix[k][q];
            }
            let (vkp, vkq) = (vectors[k][p], vectors[k][q]);
            vectors[k][p] = c * vkp - s * vkq;
            vectors[k][q] = s * vkp + c * vkq;
        }
        matrix[p][p] = c * c * app - 2.0 * s * c * apq + s * s * aqq;
        matrix[q][q] = s * s * app + 2.0 * s * c * apq + c * c * aqq;
        matrix[p][q] = 0.0;
        matrix[q][p] = 0.0;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::symmetric_eigen;

    fn assert_reconstruction<const N: usize>(matrix: [[f64; N]; N]) {
        let (values, vectors) = symmetric_eigen(matrix).unwrap();
        for i in 0..N {
            for j in 0..N {
                let reconstructed: f64 = (0..N)
                    .map(|k| values[k] * vectors[i][k] * vectors[j][k])
                    .sum();
                assert!((reconstructed - matrix[i][j]).abs() < 1e-10);
                let dot: f64 = (0..N).map(|k| vectors[k][i] * vectors[k][j]).sum();
                let expected = if i == j { 1.0 } else { 0.0 };
                assert!((dot - expected).abs() < 1e-10);
            }
        }
    }

    #[test]
    fn reconstructs_a_three_dimensional_covariance() {
        assert_reconstruction([[4.0, 1.0, -2.0], [1.0, 3.0, 0.5], [-2.0, 0.5, 5.0]]);
        assert_reconstruction([[0.0; 3]; 3]);
    }

    #[test]
    fn reconstructs_a_four_dimensional_fit_and_rejects_invalid_matrices() {
        assert_reconstruction([
            [3.0, 0.2, -0.4, 1.0],
            [0.2, 2.0, 0.6, 0.0],
            [-0.4, 0.6, 1.0, -0.3],
            [1.0, 0.0, -0.3, 4.0],
        ]);
        assert!(symmetric_eigen([[f64::NAN]]).is_none());
        assert!(symmetric_eigen([[f64::INFINITY]]).is_none());
        assert!(symmetric_eigen([[1.0, 2.0], [3.0, 4.0]]).is_none());
        assert!(symmetric_eigen::<0>([]).is_none());
    }
}
