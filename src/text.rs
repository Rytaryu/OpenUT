//! The texts of the screens and notices, one module per file of
//! `docs/design/ui/text/` (docs/design/localization.md, chapter 3).
//!
//! `build.rs` writes a function per text. Call it as `<file>::<item>`, the form
//! that `cargo run -p openut-text -- check` looks for. This file adds only the
//! choices that more than one place makes in the same way.

use openut_core::display::ConnectionAdvice;
use openut_core::tracker::HubNumber;
use openut_runtime::operations::Conflict;

use crate::language::Language;

include!(concat!(env!("OUT_DIR"), "/text.rs"));

/// The headline and the action for people whose trackers do not connect.
pub const fn connection_advice(
    language: Language,
    advice: ConnectionAdvice,
) -> (&'static str, &'static str) {
    match advice {
        ConnectionAdvice::PowerOn => (
            main_window::waiting_for_trackers(language),
            main_window::power_on_trackers(language),
        ),
        ConnectionAdvice::Retry => (
            main_window::no_tracker_connected(language),
            main_window::restart_trackers_or_pair(language),
        ),
        ConnectionAdvice::Reconnect => (
            main_window::no_tracker_connected(language),
            main_window::restart_trackers(language),
        ),
        ConnectionAdvice::Pair => (
            main_window::no_tracker_connected(language),
            main_window::pair_trackers(language),
        ),
        ConnectionAdvice::FirstPair => (
            main_window::no_paired_tracker(language),
            main_window::pair_trackers(language),
        ),
        ConnectionAdvice::FirstPairHub => (
            main_window::no_paired_tracker(language),
            main_window::pair_in_hub(language),
        ),
        ConnectionAdvice::UnknownHost => (
            main_window::connected_before_start(language),
            main_window::restart_all_trackers(language),
        ),
    }
}

/// What the other texts call a tracker: its number and the end of its serial
/// number, as far as they are known.
pub fn tracker_name(language: Language, number: Option<HubNumber>, tail: Option<&str>) -> String {
    match (number, tail) {
        (Some(HubNumber(number)), Some(tail)) => {
            common::tracker_number_tail(language, number, tail)
        }
        (Some(HubNumber(number)), None) => common::tracker_number(language, number),
        (None, Some(tail)) => common::tracker_tail(language, tail),
        (None, None) => common::tracker(language).to_owned(),
    }
}

/// The headline and the action for a tracker that cannot reach the others.
pub fn tracker_not_linked(language: Language, tail: Option<&str>) -> (String, &'static str) {
    (
        main_window::tracker_not_linked(language, tracker_name(language, None, tail)),
        main_window::restart_tracker(language),
    )
}

/// Another operation has to finish first: the headline and the action.
pub const fn operation_running(
    language: Language,
    running: Conflict,
) -> (&'static str, &'static str) {
    match running {
        Conflict::Pairing => (
            common::pairing_running(language),
            common::retry_after_pairing(language),
        ),
        Conflict::Setup => (
            common::setup_running(language),
            common::retry_after_setup(language),
        ),
        Conflict::Power => (
            common::powering_off(language),
            common::retry_after_power_off(language),
        ),
        Conflict::Unpair => (
            common::unpairing(language),
            common::retry_after_unpairing(language),
        ),
    }
}

/// VIVE Hub was already running: the headline and the action.
pub const fn hub_running(language: Language) -> (&'static str, &'static str) {
    (
        common::hub_running(language),
        common::quit_hub_and_retry(language),
    )
}

/// VIVE Hub started and OpenUT stopped sending: the headline and the action.
pub const fn hub_started(language: Language) -> (&'static str, &'static str) {
    (
        common::hub_started(language),
        common::quit_hub_and_restart(language),
    )
}

/// OpenUT lost data from the dongle and stopped sending: the headline and the action.
pub const fn dongle_fault(language: Language) -> (&'static str, &'static str) {
    (
        common::dongle_fault(language),
        common::restart_openut(language),
    )
}

/// There is no dongle: the headline and the action.
pub const fn dongle_missing(language: Language) -> (&'static str, &'static str) {
    (
        common::dongle_missing(language),
        common::connect_dongle_and_retry(language),
    )
}

/// The dongle came off and OpenUT stopped sending: the headline and the action.
pub const fn dongle_stopped(language: Language) -> (&'static str, &'static str) {
    (
        common::dongle_stopped(language),
        common::connect_dongle_and_restart(language),
    )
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
            let (heading, detail) = operation_running(Language::Ja, reason);
            assert!(heading.contains(operation));
            assert!(detail.ends_with("やり直してください"));
            assert!(!detail.contains("起動し直し") && !detail.contains("--try"));
        }
        let (heading, detail) = dongle_stopped(Language::Ja);
        assert!(heading.contains("ドングルが外れた"));
        assert!(detail.contains("接続し、OpenUTを再起動してください"));
    }

    #[test]
    fn a_tracker_is_named_by_whatever_is_known_about_it() {
        for (number, tail, name) in [
            (Some(3), Some("0003"), "トラッカー3（…0003）"),
            (Some(3), None, "トラッカー3"),
            (None, Some("0003"), "トラッカー（…0003）"),
            (None, None, "トラッカー"),
        ] {
            assert_eq!(
                tracker_name(Language::Ja, number.map(HubNumber), tail),
                name
            );
        }
    }
}
