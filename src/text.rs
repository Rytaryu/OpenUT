//! The texts of the screens and notices, one module per file of
//! `docs/design/ui/text/` (docs/design/localization.md, chapter 3).
//!
//! `build.rs` writes a function per text. Call it as `<file>::<item>`, the form
//! that `cargo run -p openut-text -- check` looks for. This file adds only the
//! choices that more than one place makes in the same way.

use openut_core::display::ConnectionAdvice;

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

/// The headline and the action for a tracker that cannot reach the others.
pub fn tracker_not_linked(language: Language, tail: Option<&str>) -> (String, &'static str) {
    let name = tail.map_or_else(
        || common::tracker(language).to_owned(),
        |tail| common::tracker_tail(language, tail),
    );
    (
        main_window::tracker_not_linked(language, name),
        main_window::restart_tracker(language),
    )
}
