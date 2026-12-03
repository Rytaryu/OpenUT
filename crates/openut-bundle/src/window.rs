use crate::join::JoinedRow;
use crate::report::WindowValues;
use crate::{Column, Timestamp};
use std::collections::BTreeMap;

#[derive(Clone)]
pub(crate) struct Sample {
    pub time: Timestamp,
    pub file: usize,
    pub status: u32,
    pub numbers: BTreeMap<Column, f64>,
    pub imu_pos: Option<[f64; 3]>,
    pub cv_pos: Option<[f64; 3]>,
    pub imu_rot: Option<[f64; 3]>,
}
impl Sample {
    pub fn from_joined(input: JoinedRow) -> Self {
        let numbers = Column::ALL
            .into_iter()
            .filter(|column| {
                column.arity() == 1
                    && !matches!(column, Column::Time | Column::Status | Column::MapState)
            })
            .filter_map(|column| input.row.number(column).map(|value| (column, value)))
            .collect();
        Self {
            time: input.row.time,
            file: input.file,
            status: input.row.status(),
            numbers,
            imu_pos: input.row.vector(Column::ImuPos),
            cv_pos: input.row.vector(Column::CvPos),
            imu_rot: input.row.vector(Column::ImuRot),
        }
    }
    pub fn number(&self, column: Column) -> Option<f64> {
        self.numbers.get(&column).copied()
    }
    pub fn position(&self, column: Column) -> Option<[f64; 3]> {
        match column {
            Column::ImuPos => self.imu_pos,
            Column::CvPos => self.cv_pos,
            _ => None,
        }
    }
}
pub(crate) fn seconds(first: i64, last: i64) -> f64 {
    (i128::from(last) - i128::from(first)) as f64 / 1_000_000.0
}
pub(crate) fn micros(seconds: f64) -> i64 {
    (seconds * 1_000_000.0).round().clamp(0.0, i64::MAX as f64) as i64
}
pub(crate) fn distance(left: [f64; 3], right: [f64; 3]) -> Option<f64> {
    let value = (left[0] - right[0])
        .hypot(left[1] - right[1])
        .hypot(left[2] - right[2]);
    value.is_finite().then_some(value)
}
pub(crate) fn median(values: &[f64]) -> Option<f64> {
    let mut values: Vec<_> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let middle = values.len() / 2;
    Some(if values.len() % 2 == 0 {
        values[middle - 1] / 2.0 + values[middle] / 2.0
    } else {
        values[middle]
    })
}

pub(crate) fn summarize(samples: &[Sample], minimum: usize) -> Option<WindowValues> {
    if samples.len() < minimum {
        return None;
    }
    let mut result = WindowValues {
        rows: samples.len(),
        values: BTreeMap::new(),
    };
    for column in Column::ALL {
        if column.arity() != 1 || matches!(column, Column::Time | Column::Status | Column::MapState)
        {
            continue;
        }
        let values: Vec<_> = samples
            .iter()
            .filter_map(|row| row.number(column))
            .collect();
        if values.len() >= minimum
            && let Some(value) = median(&values)
        {
            result.values.insert(column, value);
        }
    }
    Some(result)
}

#[derive(Clone, Default)]
pub(crate) struct Aggregate {
    pub rows: usize,
    pub values: BTreeMap<Column, Vec<f64>>,
}
impl Aggregate {
    pub fn add(&mut self, row: &Sample) {
        self.rows += 1;
        for (&column, &value) in &row.numbers {
            self.values.entry(column).or_default().push(value);
        }
    }
    pub fn summary(&self, minimum: usize) -> Option<WindowValues> {
        if self.rows < minimum {
            return None;
        }
        Some(WindowValues {
            rows: self.rows,
            values: self
                .values
                .iter()
                .filter_map(|(&column, values)| {
                    (values.len() >= minimum)
                        .then(|| median(values).map(|value| (column, value)))
                        .flatten()
                })
                .collect(),
        })
    }
    pub fn max(&self, column: Column) -> Option<f64> {
        self.values.get(&column)?.iter().copied().reduce(f64::max)
    }
}
