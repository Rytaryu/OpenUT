use super::*;
use serde_json::json;

pub(super) fn release(version: &str) -> Value {
    json!({
        "tag_name": format!("v{version}"), "draft": false,
        // release.yml marks every 0.x.y release and every suffixed version as a pre-release.
        "prerelease": version.starts_with("0.") || version.contains('-'),
        "html_url": format!("{RELEASES_PAGE}/tag/v{version}"),
        "body": "## Changes\nFixed a problem", "assets": []
    })
}

pub(super) fn installable(version: &str) -> Value {
    let mut entry = release(version);
    let name = format!("OpenUT-{version}-windows-x64-setup.exe");
    entry["assets"] = json!([
        {"name":name,"state":"uploaded","size":123,"digest":format!("sha256:{}","ab".repeat(32)),"browser_download_url":format!("{RELEASES_PAGE}/download/v{version}/{name}")},
        {"name":format!("{name}.sha256"),"state":"uploaded","size":100,"digest":null,"browser_download_url":format!("{RELEASES_PAGE}/download/v{version}/{name}.sha256")}
    ]);
    entry
}

fn select(current: &str, entries: Vec<Value>) -> Option<ReleaseNotice> {
    select_release(current, &serde_json::to_vec(&entries).unwrap()).unwrap()
}

#[test]
fn design_semver_examples_use_precedence_and_current_release_channel() {
    for (current, candidate, expected) in [
        ("0.1.0-beta.1", "0.1.0-beta.2", true),
        ("0.1.0-beta.1", "0.1.0-beta.1", false),
        ("0.1.0-beta.2", "0.1.0-beta.10", true),
        ("0.1.0-beta.3", "0.1.0", true),
        ("0.1.0+local", "0.1.0", false),
        // 0.x.y is the beta period: patch and minor releases, and the first stable release.
        ("0.1.0", "0.1.1", true),
        ("0.1.1", "0.2.0", true),
        ("0.1.0", "0.2.0-beta.1", true),
        ("0.9.3", "1.0.0", true),
        ("0.1.0-beta.1", "1.0.0", true),
        // No downgrade and no notice for the same number.
        ("0.1.1", "0.1.0", false),
        ("0.2.0", "0.1.9", false),
        ("0.1.0", "0.1.0", false),
        ("1.0.0", "0.9.9", false),
        // A stable 1.x or later build is offered stable releases only.
        ("1.0.0", "1.0.1", true),
        ("1.0.1", "1.1.0", true),
        ("1.2.3", "2.0.0", true),
        ("1.0.0", "1.1.0-beta.1", false),
        ("1.0.0", "2.0.0-rc.1", false),
        // A suffixed build keeps following pre-releases after 1.0.0.
        ("2.0.0-rc.1", "2.0.0-rc.2", true),
        ("2.0.0-rc.1", "2.0.0", true),
    ] {
        assert_eq!(
            select(current, vec![release(candidate)]).is_some(),
            expected,
            "{current} -> {candidate}"
        );
    }
    let mut flagged = release("1.1.0");
    flagged["prerelease"] = json!(true);
    assert!(select("1.0.0", vec![flagged.clone()]).is_none());
    assert_eq!(
        select("1.0.0", vec![flagged.clone(), release("1.0.1")])
            .unwrap()
            .version,
        "1.0.1"
    );
    assert_eq!(select("0.9.0", vec![flagged]).unwrap().version, "1.1.0");
    let mut unflagged = release("0.1.1");
    unflagged["prerelease"] = json!(false);
    assert_eq!(select("0.1.0", vec![unflagged]).unwrap().version, "0.1.1");
    assert_eq!(
        select(
            "0.1.0-beta.1",
            vec![release("0.2.0"), release("0.1.0-beta.10")]
        )
        .unwrap()
        .version,
        "0.2.0"
    );
}

#[test]
fn malformed_entries_are_ignored_without_losing_valid_releases() {
    let mut draft = release("9.0.0");
    draft["draft"] = json!(true);
    let mut invalid_tag = release("8.0.0");
    invalid_tag["tag_name"] = json!("8.0.0");
    let mut metadata = release("7.0.0");
    metadata["tag_name"] = json!("v7.0.0+build");
    assert_eq!(
        select(
            "0.1.0",
            vec![draft, invalid_tag, metadata, json!(null), release("0.2.0")]
        )
        .unwrap()
        .version,
        "0.2.0"
    );
    assert!(select("0.1.0", vec![]).is_none());
    assert!(select("1.0.0", vec![release("1.1.0-beta.1")]).is_none());
    assert!(select_release("0.1.0", b"not JSON").is_err());
    assert!(select_release("0.1.0", b"{}").is_err());
    assert!(select_release("0.1.0", &vec![b' '; RESPONSE_LIMIT + 1]).is_err());
}

#[test]
fn newest_release_is_announced_even_when_its_assets_cannot_be_installed() {
    let notice = select(
        "0.1.0-beta.1",
        vec![installable("0.1.0-beta.2"), release("0.1.0-beta.3")],
    )
    .unwrap();
    assert_eq!(notice.version, "0.1.0-beta.3");
    assert!(notice.assets.is_none());
}

#[test]
fn each_asset_requirement_is_enforced_independently() {
    let valid = installable("0.2.0");
    assert!(
        select("0.1.0", vec![valid.clone()])
            .unwrap()
            .assets
            .is_some()
    );
    let mut uppercase = valid.clone();
    uppercase["assets"][0]["digest"] = json!(format!("sha256:{}", "AB".repeat(32)));
    assert!(select("0.1.0", vec![uppercase]).unwrap().assets.is_some());
    for (index, key, value) in [
        (0, "name", json!("wrong.zip")),
        (0, "state", json!("new")),
        (0, "size", json!(0)),
        (0, "size", json!(INSTALLER_LIMIT + 1)),
        (0, "digest", json!(null)),
        (0, "digest", json!(format!("sha256:{}", "x".repeat(64)))),
        (0, "digest", json!(format!("sha256:{}", "a".repeat(63)))),
        (
            0,
            "browser_download_url",
            json!("http://github.com/Rytaryu/OpenUT/evil"),
        ),
        (1, "name", json!("wrong.sha256")),
        (1, "state", json!("new")),
        (1, "size", json!(0)),
        (1, "size", json!(CHECKSUM_LIMIT + 1)),
        (
            1,
            "browser_download_url",
            json!("https://github.com/other/repo/file"),
        ),
    ] {
        let mut entry = valid.clone();
        entry["assets"][index][key] = value;
        assert!(
            select("0.1.0", vec![entry]).unwrap().assets.is_none(),
            "asset {index} field {key}"
        );
    }
    for index in [0, 1] {
        let mut duplicate = valid.clone();
        let asset = duplicate["assets"][index].clone();
        duplicate["assets"].as_array_mut().unwrap().push(asset);
        assert!(select("0.1.0", vec![duplicate]).unwrap().assets.is_none());
    }
}

#[test]
fn public_notes_are_plain_text_limited_without_splitting_unicode() {
    let mut entry = release("0.2.0");
    entry["html_url"] = json!("https://github.com.evil.example/Rytaryu/OpenUT/releases/x");
    entry["body"] = json!("あ".repeat(501));
    let notice = select("0.1.0", vec![entry.clone()]).unwrap();
    assert_eq!(notice.page_url, RELEASES_PAGE);
    assert_eq!(notice.notes.unwrap(), format!("{}…", "あ".repeat(500)));
    entry["body"] = json!((0..11).map(|_| "line").collect::<Vec<_>>().join("\n"));
    assert_eq!(
        select("0.1.0", vec![entry.clone()])
            .unwrap()
            .notes
            .unwrap()
            .lines()
            .count(),
        10
    );
    entry["body"] = json!("## title\n[link](https://example.invalid)\u{0}\ttext");
    assert_eq!(
        select("0.1.0", vec![entry.clone()]).unwrap().notes.unwrap(),
        "## title\n[link](https://example.invalid)text"
    );
    entry["body"] = Value::Null;
    assert!(select("0.1.0", vec![entry]).unwrap().notes.is_none());
}

#[test]
fn disabled_check_has_no_transport_call_and_request_contains_only_public_constants() {
    struct Fake {
        calls: usize,
    }
    impl ReleaseTransport for Fake {
        fn get(&mut self, request: RequestSpec) -> Result<Response, CheckFailure> {
            self.calls += 1;
            assert_eq!(request, check_request());
            assert_eq!(request.url, RELEASES_URL);
            assert_eq!(request.headers.len(), 3);
            assert_eq!(request.headers[2], ("User-Agent", "OpenUT"));
            Ok(Response {
                status: 429,
                bytes: Vec::new(),
            })
        }
    }
    let mut fake = Fake { calls: 0 };
    assert_eq!(check_with(false, "0.1.0", &mut fake), Ok(None));
    assert_eq!(fake.calls, 0);
    assert_eq!(
        check_with(true, "0.1.0", &mut fake),
        Err(CheckFailure::Http(429))
    );
    assert_eq!(fake.calls, 1);
}

#[test]
fn first_check_is_due_at_startup_including_a_nonzero_clock_origin() {
    for now in [Duration::ZERO, Duration::from_secs(7_000)] {
        let mut schedule = CheckSchedule::new(true, now);
        if let Some(before) = now.checked_sub(Duration::from_nanos(1)) {
            assert!(schedule.tick(before).is_none());
        }
        assert!(schedule.tick(now).is_some());
        assert!(schedule.tick(now).is_none());
    }
}

#[test]
fn disabled_startup_does_not_schedule_a_check_until_enabled() {
    let mut schedule = CheckSchedule::new(false, Duration::ZERO);
    assert!(schedule.tick(Duration::ZERO).is_none());
    let later = CHECK_INTERVAL * 2;
    assert!(schedule.tick(later).is_none());
    schedule.set_enabled(true, later);
    assert!(schedule.tick(later).is_some());
}

#[test]
fn chronological_polling_replay_drops_disabled_results_and_retains_announced_version_on_failure() {
    let mut schedule = CheckSchedule::new(true, Duration::ZERO);
    let first = schedule.tick(Duration::ZERO).unwrap();
    assert!(schedule.tick(Duration::from_secs(20)).is_none());
    let notice = select("0.1.0", vec![release("0.2.0")]).unwrap();
    assert!(schedule.complete(first, Ok(Some(notice.clone()))));
    assert!(schedule.tick(Duration::from_secs(86_399)).is_none());
    let second = schedule.tick(Duration::from_secs(86_400)).unwrap();
    assert!(schedule.complete(second, Err(CheckFailure::Timeout)));
    assert_eq!(schedule.notice(), Some(&notice));
    let third = schedule.tick(Duration::from_secs(172_800)).unwrap();
    schedule.set_enabled(false, Duration::from_secs(172_801));
    assert!(schedule.notice().is_none());
    assert!(!schedule.complete(third, Ok(Some(notice.clone()))));
    assert!(schedule.tick(Duration::from_secs(300_000)).is_none());
    schedule.set_enabled(true, Duration::from_secs(300_001));
    let fourth = schedule.tick(Duration::from_secs(300_001)).unwrap();
    assert!(schedule.complete(fourth, Ok(Some(notice.clone()))));
    assert_eq!(schedule.notice(), Some(&notice));
    let fifth = schedule.tick(Duration::from_secs(386_401)).unwrap();
    assert!(schedule.complete(fifth, Ok(None)));
    assert!(schedule.notice().is_none());
}

#[test]
fn latest_zip_only_release_is_announced_without_selecting_an_older_installer() {
    let mut zip_only = installable("0.3.0");
    for asset in zip_only["assets"].as_array_mut().unwrap() {
        for key in ["name", "browser_download_url"] {
            let old = asset[key].as_str().unwrap();
            asset[key] = json!(old.replace("-setup.exe", ".zip"));
        }
    }
    let notice = select("0.1.0", vec![installable("0.2.0"), zip_only]).unwrap();
    assert_eq!(notice.version, "0.3.0");
    assert_eq!(notice.page_url, format!("{RELEASES_PAGE}/tag/v0.3.0"));
    assert!(notice.assets.is_none());
}

#[test]
fn asset_sizes_accept_both_inclusive_limits_and_reject_mismatched_https_urls() {
    for (setup, checksum) in [(1, 1), (INSTALLER_LIMIT, CHECKSUM_LIMIT)] {
        let mut valid = installable("0.2.0");
        valid["assets"][0]["size"] = json!(setup);
        valid["assets"][1]["size"] = json!(checksum);
        assert!(select("0.1.0", vec![valid]).unwrap().assets.is_some());
    }
    for index in [0, 1] {
        for url in [
            "https://github.com/Rytaryu/OpenUT/releases/download/v9.9.9/other.exe",
            "https://github.com/Rytaryu/OpenUT/releases/download/v0.2.0/other.exe",
        ] {
            let mut invalid = installable("0.2.0");
            invalid["assets"][index]["browser_download_url"] = json!(url);
            assert!(select("0.1.0", vec![invalid]).unwrap().assets.is_none());
        }
    }
}
