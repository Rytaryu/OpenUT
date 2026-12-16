//! Console entry point for offline motion-record summaries.

use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;

use super::summary;

pub const USAGE: &str = "openut motion summary PATH [--json]";
pub const HELP: &str = "動きの記録を座標を出さずに集計します。PATHにはJSONLファイル、gzipで圧縮した記録、またはセッションのフォルダーを指定します。\n--json で集計結果をJSONで出力します。\n毎秒の件数は記録の時刻を1秒ごとに区切り、最初の観測がある秒から最後の観測がある秒までを対象にします。観測のない秒も0件に含めます。\n状態ごとの時間の割合は次の姿勢まで1秒未満の区間を直前の状態の時間として計算します。1秒以上の間隔と最後の姿勢より後の時間は含めません。\nHMDと左右のコントローラーの割合は、SteamVRの姿勢の全行を分母にします。機器がない行は姿勢が正しい行に数えません。";
pub const READ_ERROR: &str = "動きの記録を読めませんでした。";
pub const WRITE_ERROR: &str = "集計結果を表示できませんでした。";

#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    pub path: PathBuf,
    pub json: bool,
}

pub fn parse_args(mut args: impl Iterator<Item = OsString>) -> Result<Option<Options>, String> {
    let usage = || USAGE.to_owned();
    let command = args.next().ok_or_else(usage)?;
    if (command == "--help" || command == "-h") && args.next().is_none() {
        return Ok(None);
    }
    if command != "summary" {
        return Err(usage());
    }
    let first = args.next().ok_or_else(usage)?;
    if first == "--help" || first == "-h" {
        return if args.next().is_none() {
            Ok(None)
        } else {
            Err(usage())
        };
    }
    let path = if first == "--" {
        args.next().ok_or_else(usage)?
    } else {
        if first.to_string_lossy().starts_with('-') {
            return Err(usage());
        }
        first
    };
    if path.is_empty() {
        return Err(usage());
    }
    let json = match args.next() {
        None => false,
        Some(flag) if flag == "--json" => true,
        _ => return Err(usage()),
    };
    if args.next().is_some() {
        return Err(usage());
    }
    Ok(Some(Options {
        path: path.into(),
        json,
    }))
}

pub fn run(args: impl Iterator<Item = OsString>, out: &mut impl Write) -> Result<(), String> {
    run_with_diagnostics(args, out, &mut std::io::stderr().lock())
}

pub fn run_with_diagnostics(
    args: impl Iterator<Item = OsString>,
    out: &mut impl Write,
    diagnostics: &mut impl Write,
) -> Result<(), String> {
    let Some(options) = parse_args(args)? else {
        return writeln!(out, "{USAGE}\n{HELP}").map_err(|_| WRITE_ERROR.to_owned());
    };
    let report = summary::read(&options.path).map_err(|_| READ_ERROR.to_owned())?;
    if report.skipped.unjoined_segments != 0 {
        writeln!(diagnostics, "{}", super::ReadError::HeaderMismatch)
            .map_err(|_| WRITE_ERROR.to_owned())?;
    }
    if options.json {
        summary::write_json(&report, out)
    } else {
        summary::write_text(&report, out)
    }
    .map_err(|_| WRITE_ERROR.to_owned())
}
