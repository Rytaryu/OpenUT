//! Independent evaluations, collected in their original order before rendering.

use crate::motion_record::{ReadError, Reader};
use std::path::Path;

pub(super) fn map_ordered<T: Sync, R: Send>(
    items: &[T],
    jobs: usize,
    run: impl Fn(&T) -> Result<R, ReadError> + Sync,
) -> Result<Vec<R>, ReadError> {
    if jobs == 0 {
        return Err(ReadError::InvalidInput);
    }
    if jobs == 1 || items.len() < 2 {
        return items.iter().map(run).collect();
    }
    let workers = jobs.min(items.len());
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        let mut failed = None;
        for worker in 0..workers {
            let run = &run;
            match std::thread::Builder::new().spawn_scoped(scope, move || {
                items
                    .iter()
                    .enumerate()
                    .skip(worker)
                    .step_by(workers)
                    .map(|(index, item)| (index, run(item)))
                    .collect::<Vec<_>>()
            }) {
                Ok(handle) => handles.push(handle),
                Err(error) => {
                    failed = Some(ReadError::Io(error.kind()));
                    break;
                }
            }
        }
        let mut results: Vec<_> = (0..items.len()).map(|_| None).collect();
        // Join every worker even after a spawn, input, or worker failure.
        for handle in handles {
            match handle.join() {
                Ok(values) => {
                    for (index, value) in values {
                        results[index] = Some(value);
                    }
                }
                Err(_) => failed = Some(ReadError::InvalidInput),
            }
        }
        if let Some(error) = failed {
            return Err(error);
        }
        results
            .into_iter()
            .map(|value| value.ok_or(ReadError::InvalidInput)?)
            .collect()
    })
}

/// Count recording passes in tests, without retaining any recording in memory.
pub(super) fn open(path: &Path) -> Result<Reader, ReadError> {
    #[cfg(test)]
    if let Ok(mut counts) = opens().lock() {
        *counts.entry(path.to_owned()).or_default() += 1;
    }
    Reader::open(path)
}

#[cfg(test)]
fn opens() -> &'static std::sync::Mutex<std::collections::BTreeMap<std::path::PathBuf, usize>> {
    static OPENS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::BTreeMap<std::path::PathBuf, usize>>,
    > = std::sync::OnceLock::new();
    OPENS.get_or_init(Default::default)
}

#[cfg(test)]
pub(super) fn open_count(path: &Path) -> usize {
    opens()
        .lock()
        .ok()
        .and_then(|counts| counts.get(path).copied())
        .unwrap_or(0)
}
