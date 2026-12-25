use openut_core::notice::route;
use openut_core::rules::{RuleId, Step};
use openut_core::time::LogTime;
use openut_core::tracker::{Serial, TrackerKey, TrackerLabel as NoticeLabel};

use super::*;
use crate::paths::TestDirectory;

const SERIAL: &str = "SYNTHETIC0001";

#[derive(Default)]
struct Sink {
    percents: Vec<Option<u8>>,
    fails: bool,
}

impl NoticeSink for Sink {
    fn push(&mut self, notice: &Notice) -> io::Result<()> {
        self.percents.push(notice.battery_percent);
        if self.fails {
            Err(io::ErrorKind::PermissionDenied.into())
        } else {
            Ok(())
        }
    }
}

fn standby(other_count: usize) -> Notice {
    Notice {
        rule: RuleId::N2,
        channel: route(RuleId::N2, true),
        battery_percent: None,
        other_count,
        ..notice(true, 0)
    }
}

fn notice(steamvr_running: bool, percent: u8) -> Notice {
    Notice {
        rule: RuleId::B1,
        tracker: Some(TrackerKey(0)),
        episode: 1,
        serial: Some(Serial(SERIAL.into())),
        conn: None,
        step: Step::Raised,
        at: LogTime(0),
        target: NoticeLabel {
            hub_number: None,
            serial_tail: Some("0001".into()),
            host: false,
        },
        host: None,
        repetitions: 1,
        other_count: 0,
        push: true,
        priority: 0,
        channel: route(RuleId::B1, steamvr_running),
        battery_percent: Some(percent),
    }
}

#[test]
fn each_switch_only_silences_its_own_outlet() {
    for steamvr_running in [false, true] {
        for steamvr in [false, true] {
            for desktop in [false, true] {
                let mut vr_sink = Sink::default();
                let mut desktop_sink = Sink::default();
                let (line, result) = deliver(
                    &notice(steamvr_running, 18),
                    Some(TrackerLabel('A')),
                    NotifyConfig { steamvr, desktop },
                    Some(&mut vr_sink),
                    &mut desktop_sink,
                );
                result.unwrap();
                let vr_shown = steamvr_running && steamvr;
                let desktop_shown = !steamvr_running && desktop;
                assert_eq!(vr_sink.percents.len(), usize::from(vr_shown));
                assert_eq!(desktop_sink.percents.len(), usize::from(desktop_shown));
                let outlet = if vr_shown {
                    "VR"
                } else if desktop_shown {
                    "デスクトップ"
                } else {
                    "なし（設定でオフ）"
                };
                assert_eq!(
                    line,
                    format!("電池の通知: トラッカー A　残り 18%　出し先 {outlet}")
                );
            }
        }
    }
}

#[test]
fn a_switch_changed_while_running_applies_to_the_next_notice() {
    let directory = TestDirectory::new().unwrap();
    let path = directory.0.join("config.toml");
    std::fs::write(&path, "[notify]\nsteamvr = false\ndesktop = false\n").unwrap();
    // The runtime and the settings screen hold clones of the same control.
    let runtime = NotifyControl::open(Some(&path));
    let screen = runtime.clone();
    let mut vr_sink = Sink::default();
    let mut desktop_sink = Sink::default();
    let mut push = |percent| {
        for steamvr_running in [false, true] {
            let (_, result) = deliver(
                &notice(steamvr_running, percent),
                None,
                runtime.snapshot(),
                Some(&mut vr_sink),
                &mut desktop_sink,
            );
            result.unwrap();
        }
    };
    push(19);
    screen.set(NotifyConfig {
        steamvr: true,
        desktop: false,
    });
    push(18);
    screen.set(NotifyConfig {
        steamvr: true,
        desktop: true,
    });
    push(17);
    screen.set(NotifyConfig {
        steamvr: false,
        desktop: true,
    });
    push(16);
    assert_eq!(vr_sink.percents, [Some(18), Some(17)]);
    assert_eq!(desktop_sink.percents, [Some(17), Some(16)]);
}

#[test]
fn the_log_line_keeps_the_group_and_hides_the_serial_even_when_an_outlet_fails() {
    let mut notice = notice(false, 14);
    notice.other_count = 1;
    let mut desktop = Sink {
        fails: true,
        ..Sink::default()
    };
    for (tracker, name) in [(Some(TrackerLabel('B')), 'B'), (None, '?')] {
        let (line, result) = deliver(
            &notice,
            tracker,
            NotifyConfig::default(),
            None,
            &mut desktop,
        );
        assert_eq!(
            line,
            format!("電池の通知: トラッカー {name}　残り 14%　ほか 1 件　出し先 デスクトップ")
        );
        assert!(!line.contains("0001"));
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }
}

#[test]
fn a_standby_is_announced_only_to_a_user_in_the_headset() {
    let worn = |connected, hmd_worn| {
        Some(ClientState {
            connected,
            hmd_worn,
            ..ClientState::default()
        })
    };
    let on = |steamvr| NotifyConfig {
        steamvr,
        desktop: true,
    };
    let ready = worn(true, Some(true));
    assert!(standby_notices_allowed(on(true), ready, false));
    for (switches, vr, creating_map) in [
        (on(false), ready, false),
        (on(true), ready, true),
        (on(true), None, false),
        (on(true), worn(false, Some(true)), false),
        (on(true), worn(true, Some(false)), false),
        (on(true), worn(true, None), false),
    ] {
        assert!(!standby_notices_allowed(switches, vr, creating_map));
    }
}

#[test]
fn a_standby_notice_only_reaches_vr_and_leaves_one_anonymous_line() {
    for (steamvr, others, expected) in [
        (true, 0, "スタンバイの通知: トラッカー A　出し先 VR"),
        (
            true,
            2,
            "スタンバイの通知: トラッカー A　ほか 2 件　出し先 VR",
        ),
        // The switch can change between the check and the delivery.
        (
            false,
            0,
            "スタンバイの通知: トラッカー A　出し先 なし（設定でオフ）",
        ),
    ] {
        let mut vr = Sink::default();
        let mut desktop = Sink::default();
        let (line, result) = deliver(
            &standby(others),
            Some(TrackerLabel('A')),
            NotifyConfig {
                steamvr,
                desktop: true,
            },
            Some(&mut vr),
            &mut desktop,
        );
        result.unwrap();
        assert_eq!(line, expected);
        assert_eq!(vr.percents.len(), usize::from(steamvr));
        assert!(desktop.percents.is_empty());
    }
}
