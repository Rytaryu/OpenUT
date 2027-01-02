//! Checks the wording files of this repository.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use openut_text::{Catalog, TEXT_DIR, cli};

fn root() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

#[test]
fn the_check_command_passes() {
    cli::run(&["check".to_owned()], root()).unwrap();
}

/// Each text is the item of this name in the common file, and nothing else.
fn assert_common(texts: &[(&str, &str)]) {
    let catalog = Catalog::read(&root().join(TEXT_DIR)).unwrap();
    for (name, text) in texts {
        let found: Vec<_> = catalog
            .files
            .iter()
            .flat_map(|file| file.items.iter().map(move |item| (file, item)))
            .filter(|(_, item)| item.texts["ja"] == *text)
            .map(|(file, item)| (file.name.as_str(), item.name.as_str()))
            .collect();
        assert_eq!(found, [("common", *name)], "{text}");
    }
}

#[test]
fn tracker_names_and_durations_are_written_once_in_the_common_file() {
    assert_common(&[
        ("tracker_number_tail", "トラッカー{number}（…{tail}）"),
        ("tracker_number", "トラッカー{number}"),
        ("tracker_tail", "トラッカー（…{tail}）"),
        ("tracker_host", "★マークのトラッカー"),
        ("tracker", "トラッカー"),
        (
            "duration_hours_minutes_seconds",
            "{hours}時間{minutes}分{seconds}秒",
        ),
        ("duration_hours_minutes", "{hours}時間{minutes}分"),
        ("duration_hours_seconds", "{hours}時間{seconds}秒"),
        ("duration_hours", "{hours}時間"),
        ("duration_minutes_seconds", "{minutes}分{seconds}秒"),
        ("duration_minutes", "{minutes}分"),
        ("duration_seconds", "{seconds}秒"),
    ]);
}

#[test]
fn the_reasons_that_pairing_setup_and_power_share_are_written_once_in_the_common_file() {
    assert_common(&[
        ("hub_running", "VIVE Hubが起動しています"),
        (
            "quit_hub_and_retry",
            "VIVE Hubを終了してから、やり直してください",
        ),
        ("hub_started", "VIVE Hubが起動したので、操作を止めています"),
        (
            "quit_hub_and_restart",
            "VIVE Hubを終了してから、OpenUTを再起動してください",
        ),
        (
            "dongle_fault",
            "ドングルとの通信に問題が起きたので、操作を止めています",
        ),
        ("restart_openut", "OpenUTを再起動してください"),
        ("dongle_missing", "ドングルが接続されていません"),
        (
            "connect_dongle_and_retry",
            "ドングルをPCに接続してから、やり直してください",
        ),
        ("dongle_stopped", "ドングルが外れたので、操作を止めています"),
        (
            "connect_dongle_and_restart",
            "ドングルをPCに接続し、OpenUTを再起動してください",
        ),
        ("pairing_running", "ペアリングの途中です"),
        (
            "retry_after_pairing",
            "ペアリングが終わってから、やり直してください",
        ),
        ("setup_running", "セットアップの途中です"),
        (
            "retry_after_setup",
            "セットアップが終わってから、やり直してください",
        ),
        ("powering_off", "トラッカーの電源を切っています"),
        (
            "retry_after_power_off",
            "電源が切れてから、やり直してください",
        ),
        ("unpairing", "ペアリングを解除しています"),
        (
            "retry_after_unpairing",
            "解除が終わってから、やり直してください",
        ),
    ]);
}

/// The place for a text that two screens show is the common file. A text that
/// only looks the same and needs another translation can be excepted here.
#[test]
fn a_text_is_not_written_again_in_another_file() {
    let catalog = Catalog::read(&root().join(TEXT_DIR)).unwrap();
    let mut files: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    for file in &catalog.files {
        for item in &file.items {
            // The places where a line may break do not make another text.
            files
                .entry(item.texts["ja"].replace('|', ""))
                .or_default()
                .insert(&file.name);
        }
    }
    files.retain(|_, files| files.len() > 1);
    assert_eq!(files, BTreeMap::new());
}

/// The screens whose texts are all in the wording files, with the Japanese that
/// stays in the code: the lines of the application log, which are not translated.
const SCREENS: &[(&str, &[&str])] = &[
    ("src/ui/setup.rs", &[]),
    ("src/ui/setup/model.rs", &[]),
    ("src/ui/setup/art.rs", &[]),
    ("src/ui/setup/art/room.rs", &[]),
    ("src/ui/setup/art/scenes.rs", &[]),
    ("src/notify/message.rs", &[]),
    ("src/notify/toast.rs", &[]),
    (
        "src/notify/steamvr.rs",
        &[
            "VR 内の通知をほかの画面より手前に表示する設定ができませんでした（{error}）。",
            "SteamVR の応答を受け取れませんでした。",
            "VR 通知のオーバーレイを作成できませんでした。",
            "VR 通知を表示できませんでした。",
            "VR 通知を非表示にできませんでした。",
            "VR 通知のオーバーレイを解除できませんでした。",
            "VR 通知の画像を SteamVR に渡せませんでした。",
        ],
    ),
    ("src/steamvr/board/model.rs", &[]),
    ("src/steamvr/board/pixels.rs", &[]),
    ("src/notify/steamvr/pixels.rs", &[]),
    (
        "src/autostart.rs",
        &[
            "Windowsの自動起動の登録先を比較できませんでした。",
            "Windows の自動起動の登録",
            "Windows の自動起動の解除",
            "Windows の自動起動の登録を起動時に修復できませんでした（{error:?}）。",
            "Windows の自動起動の登録",
        ],
    ),
    ("src/ui/desktop/exit.rs", &[]),
    ("src/ui/desktop/frame.rs", &[]),
    ("src/ui/desktop/pairing.rs", &[]),
    (
        "src/ui/desktop/release.rs",
        &[
            "更新　来歴の証明を確認しました",
            "更新　停止　インストールしたOpenUTではない",
            "設定の保存",
            "設定の保存",
        ],
    ),
    ("src/ui/desktop/render.rs", &[]),
    ("src/ui/desktop/render/pairing.rs", &[]),
    ("src/ui/desktop/render/power.rs", &[]),
    ("src/ui/desktop/render/release.rs", &[]),
    ("src/ui/desktop/render/settings.rs", &[]),
    ("src/ui/desktop/render/settings/release.rs", &[]),
    ("src/ui/desktop/render/unpair.rs", &[]),
    (
        "src/ui/desktop/settings.rs",
        &["音声案内の設定の保存", "通知の設定の保存"],
    ),
    ("src/ui/desktop/setup.rs", &[]),
    (
        "src/ui/licenses.rs",
        &[
            "ライセンスの場所の取得",
            "ライセンスフォルダーの確認",
            "ライセンスフォルダーの確認",
            "ライセンスフォルダーを開く操作",
        ],
    ),
    ("src/ui/pairing.rs", &[]),
    ("src/ui/power.rs", &[]),
    ("src/ui/release.rs", &[]),
    ("src/ui/view.rs", &[]),
    ("src/ui/view/settings.rs", &[]),
    // LG4: error state carries causes; remaining literals are diagnostics or the font probe.
    ("src/failure.rs", &[]),
    ("src/early_error.rs", &[]),
    ("src/restart.rs", &[]),
    ("src/restart/update.rs", &[]),
    ("src/run/capture.rs", &[]),
    (
        "src/run/trial_io.rs",
        &["OpenUT の終了処理を終えました（選んでから {} ms）。"],
    ),
    ("src/ui/desktop.rs", &[]),
    ("src/ui/desktop/fonts.rs", &[]),
    ("src/ui/desktop/shell.rs", &[]),
    (
        "src/ui/desktop/trial.rs",
        &[
            "OpenUT を起動し直します。",
            "更新　{} → {}　インストーラーを起動します",
            "OpenUT を起動し直します。",
        ],
    ),
    ("src/ui/exit.rs", &[]),
    (
        "src/report.rs",
        &[
            "登録済み",
            "未登録",
            "無効",
            "確認できない",
            "不明",
            "あり",
            "なし",
            "不明",
            "不明",
            "不明",
            "設定: （読めない値）\\n",
            "（既定と違う。値は入れない）",
            "（読めない値）",
            "（読めない値）",
            "知らない設定の項目: {unknown}\\n",
        ],
    ),
    ("src/report_io.rs", &[]),
    (
        "src/config.rs",
        &[
            "設定を読めなかったため、既定値を使います。",
            "設定の形式が違うため、既定値を使います。",
            "bridge.port は 1〜65535 にしてください。既定値を使います。",
            "bridge.send_velocity は true または false、angular_velocity は 'off'、'body'、'local' のどれか、extra_prediction_ms は 0〜50 の整数にしてください。不正な項目だけ、それぞれ true、'local'、0 を使います。",
            "bridge.identify_wait_ms は 1,000〜30,000 の整数にしてください。既定値の 10,000 ms を使います。",
            "record.motion は true または false にしてください。false を使います。",
            "estimate.mode は 'hold' か 'estimate'、report は 'rotation_only' か 'tracked'、runaway と history は true または false、method は 'joint' か 'ridge'、gate は 'score' か 'turn'、turn_torso_deg、turn_foot_deg、turn_undecided_deg は 0〜180 の整数にしてください。不正な項目には既定値を使います。",
            "space.axis_map は向きを反転しない軸の組にしてください。既定値を使います。",
            "space.body_rotation を読み取れません。既定値を使います。",
            "space.body_origin を読み取れません。既定値を使います。",
            "space.origin_change を読み取れません。既定値を使います。",
            "K4 の設定値が不正なため、既定値を使います。",
            "k4.client_relink_max は 0〜5 の整数にしてください。既定値の 2 回を使います。",
            "k4.standby_restart_s は 0 か 600〜890 の整数にしてください。0（送り直さない）を使います。",
            "tracker.camera_fps は 50 か 60 にしてください。VIVE Hub のログか既定値を使います。",
            "セットアップの設定値が不正なため、既定値を使います。",
            "セットアップの角度が判定の条件を満たさないため、上・下・左右・旋回の4つに既定値を使います。",
            "監視の設定値が不正なため、既定値を使います。",
            "規則・集計・通知の設定名を読み取れません。",
            "規則・集計・通知の設定値を読み取れません。",
            "以前の trackers 設定は読み飛ばしました。",
        ],
    ),
    ("src/watcher/runtime/session.rs", &["設定の保存"]),
    (
        "src/single_instance/windows.rs",
        &["OpenUTの二重起動を確認できませんでした"],
    ),
];

#[test]
fn the_converted_screens_have_only_log_lines_in_japanese() {
    for (path, expected) in SCREENS {
        let source = fs::read_to_string(root().join(path)).unwrap();
        let found: Vec<_> = strings(without_tests(&source))
            .into_iter()
            .filter(|text| text.chars().any(is_japanese))
            .collect();
        assert_eq!(found, *expected, "{path}");
    }
}

/// The modules of tests are at the end of a file, or in files of their own.
fn without_tests(source: &str) -> &str {
    source
        .match_indices("#[cfg(test)]")
        .map(|(at, _)| at)
        .find(|&at| {
            source[at..].lines().nth(1).is_some_and(|line| {
                (line.starts_with("mod ") || line.starts_with("pub(super) mod "))
                    && line.ends_with('{')
            })
        })
        .map_or(source, |at| &source[..at])
}

fn is_japanese(letter: char) -> bool {
    matches!(letter, 'ぁ'..='ヿ' | '一'..='鿿')
}

/// The contents of the ordinary string literals, outside the line comments.
fn strings(source: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut letters = source.chars().peekable();
    while let Some(letter) = letters.next() {
        match letter {
            '/' if letters.peek() == Some(&'/') => {
                letters.by_ref().find(|&letter| letter == '\n');
            }
            '"' => {
                let mut text = String::new();
                while let Some(letter) = letters.next().filter(|&letter| letter != '"') {
                    text.push(letter);
                    if letter == '\\' {
                        text.extend(letters.next());
                    }
                }
                found.push(text);
            }
            _ => {}
        }
    }
    found
}

#[test]
fn test_module_visibility_does_not_hide_the_production_texts() {
    for visibility in ["", "pub(super) "] {
        let source = format!(
            "const LABEL: &str = \"画面\";\n#[cfg(test)]\n{visibility}mod tests {{\nconst EXPECTED: &str = \"期待値\";\n}}"
        );
        assert_eq!(strings(without_tests(&source)), ["画面"]);
    }
    let source = "#[cfg(test)]\nfn helper() {}\nconst LABEL: &str = \"画面\";";
    assert_eq!(strings(without_tests(source)), ["画面"]);
}

#[test]
fn five_languages_keep_their_declared_order() {
    let catalog = Catalog::read(&root().join(TEXT_DIR)).unwrap();
    assert_eq!(
        catalog
            .languages
            .iter()
            .map(|language| language.tag.as_str())
            .collect::<Vec<_>>(),
        ["ja", "en", "zh-Hans", "zh-Hant", "ko"]
    );
    assert_eq!(
        catalog
            .languages
            .iter()
            .map(|language| language.released)
            .collect::<Vec<_>>(),
        [true, true, true, true, true]
    );
    let hant = catalog
        .languages
        .iter()
        .find(|language| language.tag == "zh-Hant")
        .unwrap();
    assert_eq!(hant.name, "繁體中文");
    assert_eq!(hant.installer, "chinesetraditional");
}
