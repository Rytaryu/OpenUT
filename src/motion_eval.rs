//! Coordinate-free, deterministic offline evaluation of motion recordings.

mod replay;
mod report;
mod select;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;

use openut_space::estimate::Params;

pub use report::Report;
pub use select::{GridWindow, Rejected, select_windows};

pub const USAGE: &str = "openut motion eval PATH... [--json] [--set NAME=VALUE]...";
pub const HELP: &str = "動きの記録を再生し、喪失中の位置推定と位置の固定を比較します。座標は出力せず、入力を書き換えません。PATHにはJSONL、gzipで圧縮した記録、またはセッションのフォルダーを指定します。複数のPATHは別々の記録として再生します。\n--json で集計結果をJSONで出力します。\n--set NAME=VALUE で推定の仮の値を変更します。";
const READ_ERROR: &str = "動きの記録を読めませんでした。";
const WRITE_ERROR: &str = "評価結果を表示できませんでした。";

#[derive(Clone, Debug)]
pub struct Options {
    pub paths: Vec<PathBuf>,
    pub json: bool,
    pub params: Params,
    pub runaway: bool,
    pub overrides: BTreeMap<String, String>,
}

pub fn parse_args(args: impl Iterator<Item = OsString>) -> Result<Option<Options>, String> {
    let mut options = Options {
        paths: Vec::new(),
        json: false,
        params: Params::default(),
        runaway: false,
        overrides: BTreeMap::new(),
    };
    let args: Vec<_> = args.collect();
    if args.len() == 1 && (args[0] == "--help" || args[0] == "-h") {
        return Ok(None);
    }
    let mut args = args.into_iter();
    let mut operands = false;
    while let Some(arg) = args.next() {
        if operands {
            if arg.is_empty() {
                return Err(USAGE.to_owned());
            }
            options.paths.push(arg.into());
        } else if arg == "--" {
            operands = true;
        } else if arg == "--json" && !options.json {
            options.json = true;
        } else if arg == "--set" {
            let value = args.next().ok_or_else(|| USAGE.to_owned())?;
            let value = value.to_str().ok_or_else(|| USAGE.to_owned())?;
            let (name, value) = value.split_once('=').ok_or_else(|| USAGE.to_owned())?;
            if options.overrides.contains_key(name) {
                return Err("同じ設定を複数回指定できません。".to_owned());
            }
            if name == "runaway" {
                options.runaway = match value {
                    "true" => true,
                    "false" => false,
                    _ => return Err("推定の設定値を確認できませんでした。".to_owned()),
                };
            } else {
                options
                    .params
                    .set(name, value)
                    .map_err(|_| "推定の設定名または設定値を確認できませんでした。".to_owned())?;
            }
            options.overrides.insert(name.to_owned(), value.to_owned());
        } else if arg.is_empty() || arg.to_string_lossy().starts_with('-') {
            return Err(USAGE.to_owned());
        } else {
            options.paths.push(arg.into());
        }
    }
    if options.paths.is_empty() {
        return Err(USAGE.to_owned());
    }
    Ok(Some(options))
}

pub fn evaluate(options: &Options) -> Result<Report, crate::motion_record::ReadError> {
    replay::evaluate(options)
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
    let report = evaluate(&options).map_err(|_| READ_ERROR.to_owned())?;
    if report.skipped.unjoined_segments != 0 {
        writeln!(
            diagnostics,
            "{}",
            crate::motion_record::ReadError::HeaderMismatch
        )
        .map_err(|_| WRITE_ERROR.to_owned())?;
    }
    if options.json {
        report::write_json(&report, out)
    } else {
        report::write_text(&report, out)
    }
    .map_err(|_| WRITE_ERROR.to_owned())
}

#[cfg(test)]
mod tests;
