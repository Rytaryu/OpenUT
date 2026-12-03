//! Shared text for operation conflicts and a latched dongle stop.

use openut_runtime::operations::Conflict;

pub(super) const TRIAL_DISABLED: (&str, &str) = (
    "--try MVPを付けずに起動しています",
    "openut run --try MVPで起動し直してください",
);

pub(super) const DONGLE_STOPPED: (&str, &str) = (
    "ドングルが外れたので、操作を止めています",
    "ドングルをPCに接続し、OpenUTを起動し直してください",
);

pub(super) const fn conflict(reason: Conflict) -> (&'static str, &'static str) {
    match reason {
        Conflict::Pairing => (
            "ペアリングの途中です",
            "ペアリングが終わってから、やり直してください",
        ),
        Conflict::Setup => (
            "セットアップの途中です",
            "セットアップが終わってから、やり直してください",
        ),
        Conflict::Power => (
            "トラッカーの電源を切っています",
            "電源が切れてから、やり直してください",
        ),
        Conflict::Unpair => (
            "ペアリングを解除しています",
            "解除が終わってから、やり直してください",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflicts_explain_which_operation_must_finish_without_requesting_restart() {
        for (reason, operation) in [
            (Conflict::Pairing, "ペアリング"),
            (Conflict::Setup, "セットアップ"),
            (Conflict::Power, "電源"),
            (Conflict::Unpair, "解除"),
        ] {
            let (heading, detail) = conflict(reason);
            assert!(heading.contains(operation));
            assert!(detail.ends_with("やり直してください"));
            assert!(!detail.contains("起動し直し") && !detail.contains("--try"));
        }
        assert!(DONGLE_STOPPED.0.contains("ドングルが外れた"));
        assert!(
            DONGLE_STOPPED
                .1
                .contains("接続し、OpenUTを起動し直してください")
        );
    }
}
