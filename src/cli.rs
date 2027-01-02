use openut::failure::Failure;
use openut::language::Language;
use std::collections::BTreeSet;
use std::env;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
#[cfg(any(windows, test))]
use std::iter::Peekable;
use std::ops::RangeInclusive;
use std::path::{self, Path, PathBuf};
use std::time::Duration;

use openut::{
    calib_attempt,
    calib_attempt_report::{
        write_comparison_report, write_motion_report, write_overlap_report, write_report,
    },
    calib_compare::{self, Method},
    calib_flow::{CalibrationAttempt, CalibrationFlowConfig, replay_attempt_with_motion},
    driver_reg::{self, DriverAction},
    run,
    steamvr_settings::HubToggle,
};
use openut_anonymize::{Batch, anonymize};
use openut_hublog::decode::decode_utf16le_text;
use openut_space::{
    AxisMap,
    calib::{FigureEightConfig, ScaleEstimator, ScaleMethod, Stage2Reference},
};

#[path = "bundle_cli.rs"]
mod bundle_cli;
mod watcher;

const MAP_NAME: &str = "openut-anonymize-map.tsv";
const USAGE: &str = "openut anonymize --out-dir DIR --map-dir DIR [--pc-name NAME] LOG...";
pub(crate) const DESKTOP_USAGE: &str = "openut [--autostart] [--config FILE] | openut --log-watch";
const RUN_USAGE: &str = "openut run [--config FILE]";
const DRIVER_USAGE: &str = "openut driver register | openut driver unregister | openut driver hub-off | openut driver hub-on | openut driver status";
#[cfg(feature = "ui-probe")]
const UI_PROBE_USAGE: &str = "openut ui-probe";
const CALIB_COMPARE_USAGE: &str =
    "openut calib-compare DIRECTORY [--methods a,b,...] [--OPTION VALUE ...] | --help";
const CALIB_COMPARE_OPTIONS: &str = "\
フォルダーのJSON記録を試行の開始時刻の順に比べます。同じ時刻ならファイル名の順に並べます。入力は書き換えません。
  --methods a,b,...（指定した順に出力）
  saved, scale1, joint-3, static-3, static-5, static-10, static-none,
  accel-3, accel-5, accel-10, accel-none, hist-2, hist-3, hist-5, hist, hist-carry
  --history-clear-before FILE（その記録の前で履歴を消去。複数指定可）
履歴はフォルダー内の完了した試行の八の字の推定から作ります。
hist は標準誤差から履歴の中心と幅を求め、地図が替わった印のある記録の前で履歴を消去します。
hist-carry は履歴を消去する前の中心を幅の広い事前分布として引き継ぎます。使う場合は --methods で指定してください。
hist-2・hist-3・hist-5 は12/15の規則で計算します。消去の指定はすべての履歴に適用します。
完了後の倍率は評価用の参考値で、履歴には使いません。
再生の引数はすべての方式に当てます。使える引数は calib-replay --help を参照してください。
次の引数は使えません。
  --scale-method --scale-estimator --scale-prior-center --scale-prior-sd --min-scale --max-scale
  --transform-from --compare-with
別の試行の評価には、同じ日・同じ地図・同じSteamVRの空間の記録を使ってください。";
const CALIB_REPLAY_USAGE: &str = "openut calib-replay FILE [--OPTION VALUE ...] | --help";
const CALIB_REPLAY_OPTIONS: &str = "\
組と時刻
  --min-correlation --max-offset-ms --offset-step-ms --max-sample-gap-ms
  --speed-window-ms --correlation-window-ms --reevaluate-interval-ms
  --switch-after-ms --refine-window-ms
  --fine-offset-ms --orientation-offset-ms
八の字
  --min-moving-speed-m-s --paired-base-m-s --paired-speed-fraction
  --turn-window-ms --min-turn-deg --min-turn-second-std-m --max-sample-interval-ms
進捗
  --required-duration-ms --required-horizontal-std-m --required-second-std-m
  --counting-hold-ms --hint-delay-ms --hint-min-motion-ms
  --uncorrelated-min-motion-ms --small-min-duration-ms
計算
  --timeout-ms --fit-grace-ms --fit-retry-interval-ms
  --known-axis-group (+x+y+z などの軸の並べ替え、または none)
  --min-axis-residual-ratio --axis-residual-floor --axis-position-unit-m
  --axis-orientation-unit-deg --theta-orientation-weight --min-pivot-ratio
  --max-position-rms-m --max-orientation-spread-deg --lever-regularization
  --scale-observability-min-m --min-scale --max-scale --fix-scale (true または false)
  --scale-se-max --scale-jackknife-blocks
  --scale-prior-center --scale-prior-sd --scale-se-inflation --scale-se-floor --scale-hac-lag
  --scale-method (staged または joint)
  --stage2-reference (pivot または grip)
  --scale-estimator (static または accel)
  --accel-half-window-ms (50〜500) --accel-poly-order (2 または 3)
  --accel-min-fraction --accel-min-samples
  --accel-beta-min --accel-beta-max
評価
  --transform-from FILE（FILEの変換で入力の記録を評価）
  --compare-with FILE（FILEの変換と比較）";

#[cfg(any(windows, test))]
pub(crate) enum DesktopRequest {
    Integrated(run::RunOptions),
    LogWatch,
}

/// Portable builds and all console subcommands keep their existing identity.
#[cfg(any(windows, test))]
pub(crate) fn use_process_app_id(request: Option<&DesktopRequest>, installed: bool) -> bool {
    installed
        && matches!(
            request,
            Some(DesktopRequest::Integrated(_) | DesktopRequest::LogWatch)
        )
}

#[cfg(any(windows, test))]
pub(crate) fn is_desktop_arguments(first: Option<&std::ffi::OsStr>) -> bool {
    first.is_none_or(|flag| {
        matches!(
            flag.to_str(),
            Some(
                "--autostart"
                    | "--record"
                    | "--config"
                    | "--log-watch"
                    | "--try"
                    | "--updated-from"
            )
        )
    })
}

#[cfg(any(windows, test))]
pub(crate) fn desktop_request(
    args: &mut Peekable<impl Iterator<Item = OsString>>,
) -> Result<Option<DesktopRequest>, Failure> {
    let desktop = is_desktop_arguments(args.peek().map(OsString::as_os_str));
    if !desktop {
        return Ok(None);
    }
    let flags: Vec<_> = args.collect();
    if flags.iter().any(|flag| flag == "--try") {
        return Err(Failure::RemovedTry);
    }
    if flags.iter().any(|flag| flag == "--log-watch") {
        return if flags.len() == 1 {
            Ok(Some(DesktopRequest::LogWatch))
        } else {
            Err(Failure::Usage(DESKTOP_USAGE.to_owned()))
        };
    }
    let mut options = run::RunOptions {
        integrated: true,
        ..Default::default()
    };
    let mut flags = flags.into_iter();
    while let Some(flag) = flags.next() {
        match flag.to_str() {
            Some("--autostart") if !options.autostart => options.autostart = true,
            Some("--record") if !options.record => options.record = true,
            Some("--config") if options.config_path.is_none() => {
                options.config_path = Some(
                    run_value(flags.next())
                        .map_err(|_| Failure::Usage(DESKTOP_USAGE.to_owned()))?
                        .into(),
                );
            }
            _ => return Err(Failure::Usage(DESKTOP_USAGE.to_owned())),
        }
    }
    Ok(Some(DesktopRequest::Integrated(options)))
}

pub(crate) fn dispatch(mut args: impl Iterator<Item = OsString>) -> Result<i32, String> {
    let command = args.next();
    if command.as_ref().is_some_and(|arg| arg.to_str().is_none()) {
        return Err(format!("{DESKTOP_USAGE}\nopenut --help"));
    }
    let result = match command.as_deref().and_then(std::ffi::OsStr::to_str) {
        Some("anonymize") => run_anonymize(args),
        Some("watch") => {
            watcher::watch(args).map_err(|failure| failure.message(Language::Ja).into_owned())
        }
        Some("replay") => watcher::replay(args),
        Some("calib-replay") => run_calib_replay(args, &mut io::stdout().lock()),
        Some("calib-compare") => run_calib_compare(args, &mut io::stdout().lock()),
        Some("bundle") => bundle_cli::run(args, &mut io::stdout().lock()),
        Some("pose-quality") => openut::pose_quality::run(args, &mut io::stdout().lock()),
        Some("motion") => {
            let mut args = args.peekable();
            if args.peek().is_some_and(|arg| arg == "eval") {
                args.next();
                openut::motion_eval::run(args, &mut io::stdout().lock())
            } else {
                openut::motion_record::command::run(args, &mut io::stdout().lock())
            }
        }
        Some("pose-compare") => match openut::pose_compare::parse_args(args)? {
            Some(options) => openut::pose_compare::run(options),
            None => {
                println!("{}", openut::pose_compare::USAGE);
                Ok(())
            }
        },
        Some("summarize") => watcher::summarize(args),
        #[cfg(feature = "ui-probe")]
        Some("ui-probe") => match args.next().as_deref() {
            None => crate::ui::run_probe(),
            Some(flag) if (flag == "--help" || flag == "-h") && args.next().is_none() => {
                println!("{UI_PROBE_USAGE}");
                Ok(())
            }
            _ => Err(UI_PROBE_USAGE.to_owned()),
        },
        Some("run") => {
            return match parse_run(args)
                .map_err(|failure| failure.message(Language::Ja).into_owned())?
            {
                Some(options) => dispatch_run(options)
                    .map_err(|failure| failure.message(Language::Ja).into_owned()),
                None => {
                    println!("{RUN_USAGE}");
                    Ok(0)
                }
            };
        }
        Some("driver") => run_driver(args),
        Some("installer") => return run_installer(args),
        Some("--autostart") => Err(Failure::WindowsAutostart.message(Language::Ja).into_owned()),
        Some("--try") => Err(Failure::RemovedTry.message(Language::Ja).into_owned()),
        Some("--help" | "-h") | None => {
            println!(
                "OpenUT {}\n{DESKTOP_USAGE}\n{RUN_USAGE}\n{DRIVER_USAGE}\n{USAGE}\n{}\n{}\n{}\n{CALIB_REPLAY_USAGE}\n{CALIB_COMPARE_USAGE}",
                openut::VERSION,
                watcher::WATCH_USAGE,
                watcher::REPLAY_USAGE,
                watcher::SUMMARIZE_USAGE,
            );
            #[cfg(feature = "ui-probe")]
            println!("{UI_PROBE_USAGE}");
            println!("{}", bundle_cli::USAGE);
            println!("{}", openut::pose_compare::USAGE);
            println!("{}", openut::pose_quality::USAGE);
            println!("{}", openut::motion_record::command::USAGE);
            println!("{}", openut::motion_eval::USAGE);
            println!("{}", openut::motion_eval::RUNAWAYS_HELP);
            println!("{}", openut::motion_eval::LONG_HELP);
            println!("{}", openut::motion_eval::REFIT_HELP);
            println!("openut --version");
            Ok(())
        }
        Some("--version") if args.next().is_none() => {
            print!("{}", openut::build_info::current().version_output());
            Ok(())
        }
        _ => Err(format!("{DESKTOP_USAGE}\nopenut --help")),
    };
    result.map(|()| 0)
}

#[derive(Debug)]
pub(crate) struct CommandError {
    pub(crate) scene: openut::early_error::Scene,
    pub(crate) line: Failure,
}

#[cfg(any(windows, test))]
pub(crate) fn argument_error(line: Failure) -> CommandError {
    CommandError {
        scene: if matches!(line, Failure::RemovedTry) {
            openut::early_error::Scene::RemovedTry
        } else {
            openut::early_error::Scene::Arguments
        },
        line,
    }
}

/// Classify the command, not its private operands. Only the removed --try
/// diagnostic escapes a recognized subcommand's console-only error path.
pub(crate) fn dispatch_checked(args: impl Iterator<Item = OsString>) -> Result<i32, CommandError> {
    use openut::early_error::Scene;
    let args: Vec<_> = args.collect();
    // Add future command handlers (such as installer) here with dispatch.
    let subcommand = args
        .first()
        .and_then(|arg| arg.to_str())
        .is_some_and(|name| {
            matches!(
                name,
                "anonymize"
                    | "watch"
                    | "replay"
                    | "calib-replay"
                    | "calib-compare"
                    | "bundle"
                    | "pose-compare"
                    | "pose-quality"
                    | "motion"
                    | "summarize"
                    | "run"
                    | "driver"
                    | "installer"
            ) || (name == "ui-probe" && cfg!(feature = "ui-probe"))
        });
    let mut arguments = args.into_iter();
    let first = arguments.next();
    let result = match first.as_deref().and_then(std::ffi::OsStr::to_str) {
        Some("--try") => Err(Failure::RemovedTry),
        Some("--autostart") => Err(Failure::WindowsAutostart),
        Some("run") => parse_run(arguments).and_then(|options| match options {
            Some(options) => dispatch_run(options),
            None => {
                println!("{RUN_USAGE}");
                Ok(0)
            }
        }),
        Some("watch") => watcher::watch(arguments).map(|()| 0),
        _ => dispatch(first.into_iter().chain(arguments)).map_err(Failure::Raw),
    };
    result.map_err(|line| CommandError {
        scene: if matches!(line, Failure::RemovedTry) {
            Scene::RemovedTry
        } else if subcommand {
            Scene::Subcommand
        } else {
            Scene::Arguments
        },
        line,
    })
}

fn run_installer(args: impl Iterator<Item = OsString>) -> Result<i32, String> {
    run_installer_with(
        args,
        openut::installer_io::run,
        openut::installer_io::verify,
    )
}

fn run_installer_with(
    mut args: impl Iterator<Item = OsString>,
    execute: impl FnOnce(openut::installer::Operation, Option<&Path>) -> i32,
    verify: impl FnOnce(&Path, &Path, &str) -> i32,
) -> Result<i32, String> {
    use openut::installer::Operation;

    let invalid = || "インストーラーの引数を確認できませんでした。".to_owned();
    match args.next().as_deref().and_then(std::ffi::OsStr::to_str) {
        Some("prepare") => {
            let folder = args
                .next()
                .filter(|folder| !folder.is_empty())
                .ok_or_else(invalid)?;
            if args.next().is_some() {
                return Err(invalid());
            }
            Ok(execute(Operation::Prepare, Some(Path::new(&folder))))
        }
        Some("uninstall") if args.next().is_none() => Ok(execute(Operation::Uninstall, None)),
        // For release.yml only (release.md 16.8), so it is not in the usage text either.
        Some("verify") => {
            let mut operand = || args.next().filter(|operand| !operand.is_empty());
            let (Some(installer), Some(bundle), Some(version)) = (operand(), operand(), operand())
            else {
                return Err(invalid());
            };
            let version = version.to_str().ok_or_else(invalid)?;
            if args.next().is_some() {
                return Err(invalid());
            }
            Ok(verify(Path::new(&installer), Path::new(&bundle), version))
        }
        _ => Err(invalid()),
    }
}

fn run_driver(mut args: impl Iterator<Item = OsString>) -> Result<(), String> {
    let command = args.next();
    if args.next().is_some() {
        return Err(DRIVER_USAGE.to_owned());
    }
    let action = match command.as_deref().and_then(std::ffi::OsStr::to_str) {
        Some("register") => DriverAction::Register,
        Some("unregister") => DriverAction::Unregister,
        Some("hub-off") => {
            println!("{}", driver_reg::toggle_hub(HubToggle::Off)?);
            return Ok(());
        }
        Some("hub-on") => {
            println!("{}", driver_reg::toggle_hub(HubToggle::On)?);
            return Ok(());
        }
        Some("status") => {
            println!("{}", driver_reg::hub_status()?);
            return Ok(());
        }
        Some("--help" | "-h") => {
            println!("{DRIVER_USAGE}");
            return Ok(());
        }
        _ => return Err(DRIVER_USAGE.to_owned()),
    };
    driver_reg::run(action).map_err(|error| error.to_string())?;
    let result = match action {
        DriverAction::Register => "OpenUT のドライバーを SteamVR に登録しました。",
        DriverAction::Unregister => "OpenUT のドライバーを SteamVR から解除しました。",
    };
    println!("{result}");
    Ok(())
}

fn dispatch_run(options: run::RunOptions) -> Result<i32, Failure> {
    // Desktop requests are handled by main's single-instance entry before CLI
    // dispatch. The explicit `run` subcommand only parses read-only options.
    run::run_with_options(options).map(|()| 0)
}

fn parse_run(args: impl Iterator<Item = OsString>) -> Result<Option<run::RunOptions>, Failure> {
    let mut args = args.peekable();
    if args
        .peek()
        .and_then(|arg| arg.to_str())
        .is_some_and(|arg| matches!(arg, "--help" | "-h"))
    {
        let _ = args.next();
        return if args.next().is_none() {
            Ok(None)
        } else {
            Err(Failure::Usage(RUN_USAGE.to_owned()))
        };
    }
    let mut options = run::RunOptions::default();
    while let Some(flag) = args.next() {
        match flag.to_str() {
            Some("--config") if options.config_path.is_none() => {
                let path = run_value(args.next()).map_err(Failure::Usage)?;
                options.config_path = Some(path.into());
            }
            Some("--record") if !options.record => options.record = true,
            Some("--try") => return Err(Failure::RemovedTry),
            _ => return Err(Failure::Usage(RUN_USAGE.to_owned())),
        }
    }
    Ok(Some(options))
}

fn run_value(value: Option<OsString>) -> Result<OsString, String> {
    value
        .filter(|value| {
            value
                .to_str()
                .is_some_and(|text| !text.is_empty() && !text.starts_with("--"))
        })
        .ok_or_else(|| RUN_USAGE.to_owned())
}

type ReplayOverride = Box<dyn Fn(&mut CalibrationFlowConfig)>;

struct CalibReplayOptions {
    path: PathBuf,
    overrides: Vec<ReplayOverride>,
    transform_from: Option<PathBuf>,
    compare_with: Option<PathBuf>,
}

fn parse_calib_replay(
    mut args: impl Iterator<Item = OsString>,
) -> Result<Option<CalibReplayOptions>, String> {
    let usage = || CALIB_REPLAY_USAGE.to_owned();
    let path = args.next().ok_or_else(usage)?;
    if path == "--help" || path == "-h" {
        return if args.next().is_none() {
            Ok(None)
        } else {
            Err(usage())
        };
    }
    let path = if path == "--" {
        args.next().ok_or_else(usage)?
    } else if path.to_string_lossy().starts_with('-') {
        return Err(usage());
    } else {
        path
    };
    if path.is_empty() {
        return Err(usage());
    }
    let mut options = CalibReplayOptions {
        path: path.into(),
        overrides: Vec::new(),
        transform_from: None,
        compare_with: None,
    };
    let mut seen = BTreeSet::new();
    while let Some(flag) = args.next() {
        let value = args.next().ok_or_else(usage)?;
        if !seen.insert(flag.clone()) {
            return Err(usage());
        }
        if flag == "--transform-from" || flag == "--compare-with" {
            if value.is_empty() || value.to_string_lossy().starts_with("--") {
                return Err(usage());
            }
            if flag == "--transform-from" {
                options.transform_from = Some(value.into());
            } else {
                options.compare_with = Some(value.into());
            }
            continue;
        }
        let change = replay_override(
            flag.to_str().ok_or_else(usage)?,
            value.to_str().ok_or_else(usage)?,
        )
        .ok_or_else(usage)?;
        options.overrides.push(change);
    }
    if seen.contains(&OsString::from("--accel-beta-min"))
        && seen.contains(&OsString::from("--accel-beta-max"))
    {
        let mut config = CalibrationFlowConfig::default();
        for change in &options.overrides {
            change(&mut config);
        }
        if config.fit.accel_beta_min >= config.fit.accel_beta_max {
            return Err(usage());
        }
    }
    Ok(Some(options))
}

struct CalibCompareOptions {
    path: PathBuf,
    methods: Vec<Method>,
    overrides: Vec<ReplayOverride>,
    history_clear_before: Vec<PathBuf>,
}

fn parse_calib_compare(
    mut args: impl Iterator<Item = OsString>,
) -> Result<Option<CalibCompareOptions>, String> {
    let usage = || CALIB_COMPARE_USAGE.to_owned();
    let path = args.next().ok_or_else(usage)?;
    if path == "--help" || path == "-h" {
        return if args.next().is_none() {
            Ok(None)
        } else {
            Err(usage())
        };
    }
    let path = if path == "--" {
        args.next().ok_or_else(usage)?
    } else if path.to_string_lossy().starts_with('-') {
        return Err(usage());
    } else {
        path
    };
    if path.is_empty() {
        return Err(usage());
    }
    let mut options = CalibCompareOptions {
        path: path.into(),
        methods: Method::ALL
            .into_iter()
            .filter(|m| *m != Method::HistCarry)
            .collect(),
        overrides: Vec::new(),
        history_clear_before: Vec::new(),
    };
    let mut seen = BTreeSet::new();
    while let Some(flag) = args.next() {
        if flag != "--history-clear-before" && !seen.insert(flag.clone()) {
            return Err(usage());
        }
        let flag = flag.to_str().ok_or_else(usage)?;
        let value = args.next().ok_or_else(usage)?;
        let value = value.to_str().ok_or_else(usage)?;
        match flag {
            "--history-clear-before" if !value.is_empty() => {
                options.history_clear_before.push(value.into())
            }
            "--history-clear-before" => return Err(usage()),
            "--methods" => options.methods = Method::parse_list(value).ok_or_else(usage)?,
            "--scale-method"
            | "--scale-estimator"
            | "--scale-prior-center"
            | "--scale-prior-sd"
            | "--min-scale"
            | "--max-scale"
            | "--transform-from"
            | "--compare-with" => return Err(usage()),
            _ => options
                .overrides
                .push(replay_override(flag, value).ok_or_else(usage)?),
        }
    }
    if seen.contains(&OsString::from("--accel-beta-min"))
        && seen.contains(&OsString::from("--accel-beta-max"))
    {
        let mut config = CalibrationFlowConfig::default();
        for change in &options.overrides {
            change(&mut config);
        }
        if config.fit.accel_beta_min >= config.fit.accel_beta_max {
            return Err(usage());
        }
    }
    Ok(Some(options))
}

fn run_calib_compare(
    args: impl Iterator<Item = OsString>,
    out: &mut impl Write,
) -> Result<(), String> {
    let Some(options) = parse_calib_compare(args)? else {
        return writeln!(out, "{CALIB_COMPARE_USAGE}\n{CALIB_COMPARE_OPTIONS}")
            .map_err(calib_output_error);
    };
    let report = calib_compare::compare_directory_with_history_clears(
        &options.path,
        &options.methods,
        &options.history_clear_before,
        |config| {
            for change in &options.overrides {
                change(config);
            }
        },
    )
    .map_err(|error| {
        format!(
            "比較するフォルダーを読み込めませんでした（{}）。",
            error.kind()
        )
    })?;
    report.write_markdown(out).map_err(calib_output_error)
}

fn replay_override(flag: &str, value: &str) -> Option<ReplayOverride> {
    let number = |range: RangeInclusive<f64>| {
        value
            .parse::<f64>()
            .ok()
            .filter(|number| range.contains(number))
    };
    let nonnegative = || number(0.0..=f64::MAX);
    let positive = || number(f64::MIN_POSITIVE..=f64::MAX);
    let millis = || value.parse::<u64>().ok().map(Duration::from_millis);
    let positive_millis = || millis().filter(|duration| !duration.is_zero());
    let offset = || value.parse::<i32>().ok().filter(|number| *number >= 0);
    // Keep parsing and destination together for each override.
    macro_rules! set {
        ($value:expr, $($field:ident).+) => {{
            let value = $value;
            Box::new(move |config: &mut CalibrationFlowConfig| config.$($field).+ = value)
        }};
    }
    Some(match flag {
        "--scale-method" => set!(
            match value {
                "staged" => ScaleMethod::Staged,
                "joint" => ScaleMethod::Joint,
                _ => return None,
            },
            fit.scale_method
        ),
        "--stage2-reference" => set!(
            match value {
                "pivot" => Stage2Reference::Pivot,
                "grip" => Stage2Reference::Grip,
                _ => return None,
            },
            fit.stage2_reference
        ),
        "--scale-estimator" => set!(
            match value {
                "static" => ScaleEstimator::Static,
                "accel" => ScaleEstimator::Accel,
                _ => return None,
            },
            fit.scale_estimator
        ),
        "--accel-half-window-ms" => set!(
            value
                .parse::<u32>()
                .ok()
                .filter(|v| (50..=500).contains(v))?,
            fit.accel_half_window_ms
        ),
        "--accel-poly-order" => set!(
            value.parse::<usize>().ok().filter(|v| matches!(v, 2 | 3))?,
            fit.accel_poly_order
        ),
        "--accel-min-fraction" => set!(
            value
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v > 0.0 && *v <= 1.0)?,
            fit.accel_min_fraction
        ),
        "--accel-min-samples" => set!(
            value.parse::<usize>().ok().filter(|v| *v > 0)?,
            fit.accel_min_samples
        ),
        "--accel-beta-min" => set!(
            value.parse::<f64>().ok().filter(|v| v.is_finite())?,
            fit.accel_beta_min
        ),
        "--accel-beta-max" => set!(
            value.parse::<f64>().ok().filter(|v| v.is_finite())?,
            fit.accel_beta_max
        ),
        "--min-correlation" => set!(number(-1.0..=1.0)?, fit.min_correlation),
        "--max-offset-ms" => set!(offset()?, fit.max_offset_ms),
        "--offset-step-ms" => set!(offset().filter(|value| *value > 0)?, fit.offset_step_ms),
        "--fine-offset-ms" => set!(offset()?, fit.fine_offset_ms),
        "--orientation-offset-ms" => set!(offset()?, fit.orientation_offset_ms),
        "--theta-orientation-weight" => set!(nonnegative()?, fit.theta_orientation_weight),
        "--scale-se-max" => set!(nonnegative()?, fit.scale_se_max),
        "--scale-jackknife-blocks" => {
            set!(value.parse::<usize>().ok()?, fit.scale_jackknife_blocks)
        }
        "--scale-prior-center" => set!(number(0.85..=1.15)?, fit.scale_prior_center),
        "--scale-prior-sd" => set!(nonnegative()?, fit.scale_prior_sd),
        "--scale-se-inflation" => set!(number(1.0..=f64::MAX)?, fit.scale_se_inflation),
        "--scale-se-floor" => set!(nonnegative()?, fit.scale_se_floor),
        "--scale-hac-lag" => set!(value.parse::<usize>().ok()?, fit.scale_hac_lag),
        "--max-sample-gap-ms" => set!(positive_millis()?, fit.max_sample_gap),
        "--speed-window-ms" => set!(positive_millis()?, fit.pair.speed_window),
        "--correlation-window-ms" => set!(positive_millis()?, fit.pair.correlation_window),
        "--reevaluate-interval-ms" => set!(millis()?, fit.pair.reevaluate_interval),
        "--switch-after-ms" => set!(millis()?, fit.pair.switch_after),
        "--refine-window-ms" => set!(offset()?, fit.pair.refine_window_ms),
        "--min-moving-speed-m-s" => set!(nonnegative()?, fit.count.min_moving_speed_m_s),
        "--paired-base-m-s" => set!(nonnegative()?, fit.count.paired_base_m_s),
        "--paired-speed-fraction" => set!(nonnegative()?, fit.count.paired_speed_fraction),
        "--turn-window-ms" => set!(positive_millis()?, fit.count.turn_window),
        "--min-turn-deg" => set!(nonnegative()?.to_radians(), fit.count.min_turn_rad),
        "--min-turn-second-std-m" => set!(nonnegative()?, fit.count.min_turn_second_std_m),
        "--max-sample-interval-ms" => set!(positive_millis()?, fit.count.max_sample_interval),
        "--required-duration-ms" => set!(positive_millis()?, fit.count.required_duration),
        "--required-horizontal-std-m" => set!(positive()?, fit.count.required_horizontal_std_m),
        "--required-second-std-m" => set!(positive()?, fit.count.required_second_std_m),
        "--counting-hold-ms" => set!(millis()?, fit.count.counting_hold),
        "--hint-delay-ms" => set!(millis()?, hint_delay),
        "--hint-min-motion-ms" => set!(positive_millis()?, hint_min_motion),
        "--uncorrelated-min-motion-ms" => set!(positive_millis()?, uncorrelated_min_motion),
        "--small-min-duration-ms" => set!(positive_millis()?, small_min_duration),
        "--timeout-ms" => set!(positive_millis()?, fit.timeout),
        "--fit-grace-ms" => set!(millis()?, fit_grace),
        "--fit-retry-interval-ms" => set!(millis()?, fit_retry_interval),
        "--known-axis-group" => {
            let group = match value {
                "none" => None,
                _ => Some(value.parse::<AxisMap>().ok()?.group()),
            };
            set!(group, fit.known_axis_group)
        }
        "--min-axis-residual-ratio" => set!(number(1.0..=f64::MAX)?, fit.min_axis_residual_ratio),
        "--axis-residual-floor" => set!(positive()?, fit.axis_residual_floor),
        "--axis-position-unit-m" => set!(positive()?, fit.axis_position_unit_m),
        "--axis-orientation-unit-deg" => {
            set!(positive()?.to_radians(), fit.axis_orientation_unit_rad)
        }
        "--min-pivot-ratio" => set!(positive()?, fit.min_pivot_ratio),
        "--max-position-rms-m" => set!(nonnegative()?, fit.max_position_rms_m),
        "--max-orientation-spread-deg" => {
            set!(nonnegative()?.to_radians(), fit.max_orientation_spread_rad)
        }
        "--lever-regularization" => set!(nonnegative()?, fit.lever_regularization),
        "--scale-observability-min-m" => set!(nonnegative()?, fit.scale_observability_min_m),
        "--min-scale" => set!(positive()?, fit.min_scale),
        "--max-scale" => set!(positive()?, fit.max_scale),
        "--fix-scale" => set!(value.parse::<bool>().ok()?, fit.fix_scale),
        _ => return None,
    })
}

fn run_calib_replay(
    args: impl Iterator<Item = OsString>,
    out: &mut impl Write,
) -> Result<(), String> {
    let Some(options) = parse_calib_replay(args)? else {
        return writeln!(out, "{CALIB_REPLAY_USAGE}\n{CALIB_REPLAY_OPTIONS}")
            .map_err(calib_output_error);
    };
    let (trace, attempt, motion) = replay_file(&options.path, &options.overrides, out)?;
    write_report(out, &attempt).map_err(calib_output_error)?;
    if let Some(path) = &options.transform_from {
        let (reference, reference_replay, _) = replay_file(path, &options.overrides, out)?;
        write_overlap_report(out, &trace, &attempt, &reference, &reference_replay)
            .map_err(calib_output_error)?;
    } else if trace.after.is_some() {
        write_overlap_report(out, &trace, &attempt, &trace, &attempt)
            .map_err(calib_output_error)?;
    }
    if let Some(path) = &options.compare_with {
        let (other, other_replay, _) = replay_file(path, &options.overrides, out)?;
        write_comparison_report(out, &attempt, &other, &other_replay)
            .map_err(calib_output_error)?;
    }
    write_motion_report(out, motion.as_ref()).map_err(calib_output_error)
}

fn replay_file(
    path: &Path,
    overrides: &[ReplayOverride],
    out: &mut impl Write,
) -> Result<
    (
        calib_attempt::AttemptTrace,
        CalibrationAttempt,
        Option<openut_space::calib::MotionDiagnostics>,
    ),
    String,
> {
    let (trace, used_defaults) =
        calib_attempt::read_with_refinement_defaults(path).map_err(|error| {
            format!(
                "キャリブレーションの試行を読み込めませんでした（{}）。",
                error.kind()
            )
        })?;
    if used_defaults {
        writeln!(
            out,
            "仕上げの設定が未記録の項目には、記録形式に応じた既定値を使います（コマンドの指定があれば優先）。"
        )
        .map_err(calib_output_error)?;
    }
    let mut config = trace.config.clone();
    for change in overrides {
        change(&mut config);
    }
    if !config.fit.valid_acceleration_settings() {
        return Err(CALIB_REPLAY_USAGE.to_owned());
    }
    if config.fit.scale_jackknife_blocks < 2 {
        config.fit.scale_jackknife_blocks = FigureEightConfig::default().scale_jackknife_blocks;
        writeln!(
            out,
            "--scale-jackknife-blocks は 2 以上で指定してください。既定の 6 を使います。"
        )
        .map_err(calib_output_error)?;
    }
    if config.fit.min_scale > config.fit.max_scale {
        return Err("キャリブレーションの倍率の下限が上限を超えています。".to_owned());
    }
    let saved_prior = config.fit.scale_method == ScaleMethod::Staged
        && !config.fit.fix_scale
        && trace.config.fit.scale_method == ScaleMethod::Staged
        && !trace.config.fit.fix_scale
        && config.fit.scale_prior_center == trace.config.fit.scale_prior_center
        && config.fit.scale_prior_sd == trace.config.fit.scale_prior_sd;
    let (mut attempt, motion) = replay_attempt_with_motion(&trace, config)
        .ok_or_else(|| "記録されたキャリブレーションの試行を再生できませんでした。".to_owned())?;
    if let Some(fit) = attempt
        .trace
        .diagnostics
        .as_mut()
        .and_then(|d| d.fit.as_mut())
    {
        if saved_prior {
            if let Some(recorded) = trace.diagnostics.as_ref().and_then(|d| d.fit.as_ref()) {
                fit.scale_prior_source = recorded.scale_prior_source;
                fit.scale_history_count = recorded.scale_history_count;
            }
        } else {
            fit.scale_prior_source = Some(openut_space::calib::ScalePriorSource::Disabled);
            fit.scale_history_count = Some(0);
        }
    }
    Ok((trace, attempt, motion))
}

fn calib_output_error(error: io::Error) -> String {
    format!(
        "キャリブレーションの結果を出力できませんでした（{}）。",
        error.kind()
    )
}

struct Input {
    path: PathBuf,
    name: String,
}

struct Options {
    output_dir: PathBuf,
    map_dir: PathBuf,
    pc_name: Option<String>,
    inputs: Vec<Input>,
}

pub(crate) fn run_anonymize(args: impl Iterator<Item = OsString>) -> Result<(), String> {
    let options = parse_options(args)?;
    let pc_name = options
        .pc_name
        .clone()
        .or_else(local_pc_name)
        .filter(|name| !name.trim().is_empty())
        .ok_or_else(|| {
            "有効な PC 名を取得できませんでした。採取元の PC 名を --pc-name に指定してください"
                .to_owned()
        })?;
    let mut decoded = Vec::with_capacity(options.inputs.len());
    for (index, input) in options.inputs.iter().enumerate() {
        let number = index + 1;
        let bytes = fs::read(&input.path).map_err(|error| {
            format!(
                "ファイル {number} を読み込めませんでした（{}）",
                error.kind()
            )
        })?;
        decoded.push(
            decode_utf16le_text(&bytes)
                .map_err(|error| format!("ファイル {number} を解読できませんでした（{error}）"))?,
        );
    }
    let logs: Vec<_> = decoded.iter().map(String::as_str).collect();
    let batch = anonymize(&logs, Some(&pc_name)).map_err(|error| error.to_string())?;
    drop(decoded);

    let (output_dir, map_dir) = prepare_directories(&options)?;
    write_batch(&options.inputs, &output_dir, &map_dir, &batch)?;
    for (index, log) in batch.outputs.iter().enumerate() {
        for warning in &log.warnings {
            eprintln!(
                "警告 ファイル {} の記録 {} に未確認の識別情報の候補があります（{}）",
                index + 1,
                warning.record,
                warning.kind
            );
        }
    }
    Ok(())
}

fn parse_options(mut args: impl Iterator<Item = OsString>) -> Result<Options, String> {
    let mut output_dir = None;
    let mut map_dir = None;
    let mut pc_name = None;
    let mut paths = Vec::new();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--out-dir") if output_dir.is_none() => {
                output_dir = Some(PathBuf::from(option_value(&mut args)?));
            }
            Some("--map-dir") if map_dir.is_none() => {
                map_dir = Some(PathBuf::from(option_value(&mut args)?));
            }
            Some("--pc-name") if pc_name.is_none() => {
                pc_name = Some(
                    option_value(&mut args)?
                        .into_string()
                        .map_err(|_| "PC 名を文字列として読み込めませんでした".to_owned())?,
                );
            }
            Some("--") => {
                paths.extend(args.map(PathBuf::from));
                break;
            }
            Some(option) if option.starts_with('-') => {
                return Err(format!("未知のオプションまたは重複した指定です。{USAGE}"));
            }
            _ => paths.push(PathBuf::from(arg)),
        }
    }
    let (Some(output_dir), Some(map_dir)) = (output_dir, map_dir) else {
        return Err(format!(
            "匿名化ログと対応表の保存先を指定してください。{USAGE}"
        ));
    };
    if paths.is_empty() {
        return Err(format!("入力ログを指定してください。{USAGE}"));
    }
    let mut seen = BTreeSet::new();
    let mut inputs = Vec::with_capacity(paths.len());
    for (index, path) in paths.into_iter().enumerate() {
        let number = index + 1;
        let name = canonical_log_name(&path).ok_or_else(|| {
            format!("ファイル {number} の名前が VIVE Hub の対象ログの形式と違います")
        })?;
        if !seen.insert(name.to_owned()) {
            return Err(format!(
                "ファイル {number} の名前が別の入力ログと重複しています"
            ));
        }
        inputs.push(Input {
            name: name.to_owned(),
            path,
        });
    }
    Ok(Options {
        output_dir,
        map_dir,
        pc_name,
        inputs,
    })
}

fn option_value(args: &mut impl Iterator<Item = OsString>) -> Result<OsString, String> {
    args.next()
        .filter(|value| {
            !value.is_empty() && !value.to_str().is_some_and(|value| value.starts_with("--"))
        })
        .ok_or_else(|| format!("オプションの値を指定してください。{USAGE}"))
}

fn canonical_log_name(path: &Path) -> Option<&str> {
    let name = path.file_name()?.to_str()?;
    let (prefix, suffix) = name.split_once('_')?;
    let day = suffix.strip_suffix(".txt")?;
    (matches!(
        prefix,
        "ViveTrackerServer" | "ViveTrackerDriver" | "ViveTrackerDongle"
    ) && day.len() == 8
        && day.bytes().all(|byte| byte.is_ascii_digit()))
    .then_some(name)
}

fn local_pc_name() -> Option<String> {
    env::var(if cfg!(windows) {
        "COMPUTERNAME"
    } else {
        "HOSTNAME"
    })
    .ok()
}

fn prepare_directories(options: &Options) -> Result<(PathBuf, PathBuf), String> {
    let output_dir = path::absolute(&options.output_dir).map_err(|error| {
        format!(
            "匿名化ログの保存先を解決できませんでした（{}）",
            error.kind()
        )
    })?;
    let map_dir = path::absolute(&options.map_dir)
        .map_err(|error| format!("対応表の保存先を解決できませんでした（{}）", error.kind()))?;
    check_separate(&output_dir, &map_dir)?;

    fs::create_dir_all(&output_dir)
        .map_err(|error| format!("匿名化ログの保存先を作れませんでした（{}）", error.kind()))?;
    fs::create_dir_all(&map_dir)
        .map_err(|error| format!("対応表の保存先を作れませんでした（{}）", error.kind()))?;
    let output_dir = fs::canonicalize(output_dir).map_err(|error| {
        format!(
            "匿名化ログの保存先を解決できませんでした（{}）",
            error.kind()
        )
    })?;
    let map_dir = fs::canonicalize(map_dir)
        .map_err(|error| format!("対応表の保存先を解決できませんでした（{}）", error.kind()))?;
    check_separate(&output_dir, &map_dir)?;
    Ok((output_dir, map_dir))
}

fn check_separate(output_dir: &Path, map_dir: &Path) -> Result<(), String> {
    if is_within(map_dir, output_dir) {
        return Err("対応表の保存先を匿名化ログの保存先の外に指定してください".to_owned());
    }
    Ok(())
}

#[cfg(not(windows))]
fn is_within(path: &Path, parent: &Path) -> bool {
    path.starts_with(parent)
}

#[cfg(windows)]
fn is_within(path: &Path, parent: &Path) -> bool {
    let mut components = path.components();
    parent.components().all(|part| {
        components.next().is_some_and(|component| {
            component.as_os_str().to_string_lossy().to_lowercase()
                == part.as_os_str().to_string_lossy().to_lowercase()
        })
    })
}

fn write_batch(
    inputs: &[Input],
    output_dir: &Path,
    map_dir: &Path,
    batch: &Batch,
) -> Result<(), String> {
    let output_paths: Vec<_> = inputs
        .iter()
        .map(|input| output_dir.join(&input.name))
        .collect();
    let map_path = map_dir.join(MAP_NAME);
    for (index, output_path) in output_paths.iter().enumerate() {
        check_absent(output_path).map_err(|error| output_error(index + 1, &error))?;
    }
    check_absent(&map_path).map_err(|error| map_error(&error))?;

    let mut created = Vec::new();
    let result = (|| {
        for (index, (output_path, log)) in output_paths.iter().zip(&batch.outputs).enumerate() {
            let mut bytes = vec![0xff, 0xfe];
            bytes.extend(log.text.encode_utf16().flat_map(u16::to_le_bytes));
            write_new(output_path, &bytes, false, &mut created)
                .map_err(|error| output_error(index + 1, &error))?;
        }
        write_new(
            &map_path,
            batch.mapping_tsv().as_bytes(),
            true,
            &mut created,
        )
        .map_err(|error| map_error(&error))
    })();
    if let Err(error) = result {
        let mut cleanup_failed = false;
        for path in created.iter().rev() {
            cleanup_failed |= fs::remove_file(path).is_err();
        }
        if cleanup_failed {
            return Err(format!(
                "{error}。作成途中のファイルを一部削除できませんでした"
            ));
        }
        return Err(error);
    }
    Ok(())
}

fn check_absent(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(io::Error::from(io::ErrorKind::AlreadyExists)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn write_new(
    path: &Path,
    bytes: &[u8],
    private: bool,
    created: &mut Vec<PathBuf>,
) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private;

    let mut file = options.open(path)?;
    created.push(path.to_path_buf());
    file.write_all(bytes)
}

fn output_error(number: usize, error: &io::Error) -> String {
    format!(
        "ファイル {number} の匿名化ログを書き出せませんでした（{}）",
        error.kind()
    )
}

fn map_error(error: &io::Error) -> String {
    format!("対応表を書き出せませんでした（{}）", error.kind())
}

#[cfg(test)]
mod command_tests {
    use super::*;

    const TRY_REMOVED: &str = "--tryはなくなりました。\n引数を付けずに起動してください";

    #[test]
    fn motion_eval_routes_to_offline_evaluation_and_preserves_summary() {
        assert_eq!(
            dispatch(["motion", "eval", "--help"].map(OsString::from).into_iter()),
            Ok(0)
        );
        assert_eq!(
            dispatch(
                ["motion", "summary", "--help"]
                    .map(OsString::from)
                    .into_iter()
            ),
            Ok(0)
        );
        let error = dispatch_checked(
            ["motion", "eval", "synthetic-record-does-not-exist"]
                .map(OsString::from)
                .into_iter(),
        )
        .unwrap_err();
        assert!(matches!(
            error.scene,
            openut::early_error::Scene::Subcommand
        ));
        assert!(
            !error
                .line
                .message(Language::Ja)
                .contains("synthetic-record-does-not-exist")
        );
        assert!(
            error
                .line
                .message(Language::Ja)
                .contains("動きの記録を読めませんでした。")
        );
    }

    #[test]
    fn calib_compare_parser_reuses_common_replay_options_and_keeps_selection_order() {
        let options = parse_calib_compare(
            [
                "--",
                "-synthetic",
                "--methods",
                "accel-5,joint-3",
                "--accel-half-window-ms",
                "200",
                "--stage2-reference",
                "grip",
                "--fix-scale",
                "true",
                "--required-duration-ms",
                "2500",
            ]
            .into_iter()
            .map(OsString::from),
        )
        .unwrap()
        .unwrap();
        assert_eq!(options.path, PathBuf::from("-synthetic"));
        assert_eq!(options.methods, vec![Method::Accel5, Method::Joint3]);
        for method in &options.methods {
            let mut config = CalibrationFlowConfig::default();
            for change in &options.overrides {
                change(&mut config);
            }
            method.configure(&mut config);
            assert_eq!(config.fit.accel_half_window_ms, 200);
            assert_eq!(config.fit.stage2_reference, Stage2Reference::Grip);
            assert!(config.fit.fix_scale);
            assert_eq!(
                config.fit.count.required_duration,
                Duration::from_millis(2500)
            );
        }
        assert_eq!(
            parse_calib_compare([OsString::from("synthetic")].into_iter())
                .unwrap()
                .unwrap()
                .methods
                .as_slice(),
            &Method::ALL[..15]
        );
    }

    #[test]
    fn calib_compare_accepts_repeated_history_clear_points_but_not_empty_names() {
        let options = parse_calib_compare(
            [
                "synthetic",
                "--methods",
                "hist-5,hist-2,hist-3,hist-carry",
                "--history-clear-before",
                "one.json",
                "--history-clear-before",
                "two.json",
            ]
            .into_iter()
            .map(OsString::from),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            options.methods,
            vec![
                Method::Hist5,
                Method::Hist2,
                Method::Hist3,
                Method::HistCarry
            ]
        );
        assert_eq!(
            options.history_clear_before,
            vec![PathBuf::from("one.json"), PathBuf::from("two.json")]
        );
        assert!(
            parse_calib_compare(
                ["synthetic", "--history-clear-before", ""]
                    .into_iter()
                    .map(OsString::from)
            )
            .is_err()
        );
        assert!(
            parse_calib_compare(
                ["synthetic", "--history-clear-before"]
                    .into_iter()
                    .map(OsString::from)
            )
            .is_err()
        );
    }

    #[test]
    fn calib_compare_adaptive_priors_match_the_actual_calib_replay_arguments() {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = env::temp_dir().join(format!(
            "openut-ca17-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&directory).unwrap();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/calib-synthetic/scale-107-accel.json");
        let raw: serde_json::Value = serde_json::from_slice(&fs::read(fixture).unwrap()).unwrap();
        for i in 0..4 {
            let mut value = raw.clone();
            value["started_at_unix_ms"] = i.into();
            value["config"]["fit"]["scale_se_max"] = 0.2.into();
            value.as_object_mut().unwrap().remove("after");
            fs::write(
                directory.join(format!("{i}.json")),
                serde_json::to_vec(&value).unwrap(),
            )
            .unwrap();
        }
        let parsed = parse_calib_compare(
            [
                directory.clone().into_os_string(),
                "--methods".into(),
                "accel-5,hist-3,hist,hist-carry".into(),
                "--history-clear-before".into(),
                "3.json".into(),
            ]
            .into_iter(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            parsed.methods,
            [
                Method::Accel5,
                Method::Hist3,
                Method::Hist,
                Method::HistCarry
            ]
        );
        for (index, clears) in [(2, &[][..]), (3, parsed.history_clear_before.as_slice())] {
            let report = calib_compare::compare_directory_with_history_clears(
                &directory,
                &parsed.methods,
                clears,
                |_| {},
            )
            .unwrap();
            let record = &report.records[3];
            let history = record.history.as_ref().unwrap();
            let prior = if clears.is_empty() {
                history.adaptive.prior
            } else {
                let carry = history.carry.unwrap();
                assert!(carry.carried.is_some());
                assert_eq!(carry.prior.count, 0);
                carry.prior
            };
            assert_eq!(prior.source, openut_space::calib::ScalePriorSource::History);
            let flags = [
                ("--scale-method", "staged".to_owned()),
                ("--scale-estimator", "accel".to_owned()),
                ("--scale-prior-center", prior.center.to_string()),
                ("--scale-prior-sd", prior.sd.to_string()),
                ("--min-scale", "0.85".to_owned()),
                ("--max-scale", "1.15".to_owned()),
            ];
            let args = std::iter::once(directory.join(&record.file_name).into_os_string()).chain(
                flags
                    .into_iter()
                    .flat_map(|(flag, value)| [flag.into(), OsString::from(value)]),
            );
            let options = parse_calib_replay(args).unwrap().unwrap();
            let mut diagnostic = Vec::new();
            let (_, direct, _) =
                replay_file(&options.path, &options.overrides, &mut diagnostic).unwrap();
            let fit = direct.trace.diagnostics.unwrap().fit.unwrap().fit.unwrap();
            let actual = record.methods[index].transform.unwrap();
            assert_eq!(actual.axis_map, fit.axis_map);
            assert_eq!(actual.position_offset_ms, fit.offset_ms);
            assert!((actual.calibration.scale - fit.calibration.scale).abs() < 1e-9);
            assert!((actual.calibration.yaw_rad - fit.calibration.yaw_rad).abs() < 1e-9);
            assert!((actual.calibration.translation - fit.calibration.translation).norm() < 1e-9);
        }
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn calib_compare_rejects_defining_selecting_duplicate_and_invalid_arguments() {
        for flag in [
            "--scale-method",
            "--scale-estimator",
            "--scale-prior-center",
            "--scale-prior-sd",
            "--min-scale",
            "--max-scale",
            "--transform-from",
            "--compare-with",
        ] {
            assert!(
                parse_calib_compare(["synthetic", flag, "1"].into_iter().map(OsString::from))
                    .is_err()
            );
        }
        for args in [
            vec![],
            vec![""],
            vec!["-synthetic"],
            vec!["--help", "extra"],
            vec!["synthetic", "--methods", "unknown"],
            vec!["synthetic", "--methods", "accel-5,accel-5"],
            vec!["synthetic", "--methods", ""],
            vec!["synthetic", "--accel-half-window-ms", "0"],
            vec!["synthetic", "--fix-scale", "yes"],
            vec![
                "synthetic",
                "--accel-beta-min",
                "0.004",
                "--accel-beta-max",
                "0.004",
            ],
            vec!["synthetic", "--methods", "saved", "--methods", "joint-3"],
        ] {
            let mut out = Vec::new();
            assert_eq!(
                run_calib_compare(args.into_iter().map(OsString::from), &mut out),
                Err(CALIB_COMPARE_USAGE.to_owned())
            );
            assert!(out.is_empty());
        }
        let mut out = Vec::new();
        run_calib_compare([OsString::from("--help")].into_iter(), &mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("{CALIB_COMPARE_USAGE}\n{CALIB_COMPARE_OPTIONS}\n")
        );
        assert!(matches!(
            dispatch_checked(
                ["calib-compare", "--invalid"]
                    .into_iter()
                    .map(OsString::from)
            ),
            Err(CommandError {
                scene: openut::early_error::Scene::Subcommand,
                ..
            })
        ));
    }

    #[test]
    fn installer_exit_codes_and_arguments_are_passed_through_without_runtime_io() {
        use openut::installer::Operation;

        for code in [0, 1, 10, 11, 12, 20, 21, 22] {
            assert_eq!(
                run_installer_with(
                    ["prepare", r"C:\Apps\OpenUT"]
                        .map(OsString::from)
                        .into_iter(),
                    |operation, folder| {
                        assert_eq!(operation, Operation::Prepare);
                        assert_eq!(folder, Some(Path::new(r"C:\Apps\OpenUT")));
                        code
                    },
                    |_, _, _| unreachable!()
                ),
                Ok(code)
            );
            assert_eq!(
                run_installer_with(
                    ["uninstall"].map(OsString::from).into_iter(),
                    |operation, folder| {
                        assert_eq!(operation, Operation::Uninstall);
                        assert!(folder.is_none());
                        code
                    },
                    |_, _, _| unreachable!()
                ),
                Ok(code)
            );
        }
    }

    #[test]
    fn installer_verify_needs_exactly_its_three_operands() {
        let run = |args: &[&str], code| {
            run_installer_with(
                args.iter().map(OsString::from),
                |_, _| unreachable!(),
                |installer, bundle, version| {
                    assert_eq!(installer, Path::new("setup.exe"));
                    assert_eq!(bundle, Path::new("setup.exe.sigstore.json"));
                    assert_eq!(version, "0.1.6");
                    code
                },
            )
        };
        let complete = ["verify", "setup.exe", "setup.exe.sigstore.json", "0.1.6"];
        for code in [0, 30, 31, 32] {
            assert_eq!(run(&complete, code), Ok(code));
        }
        let invalid = run_installer_with(std::iter::empty(), |_, _| 0, |_, _, _| 0);
        for args in [
            &complete[..1],
            &complete[..2],
            &complete[..3],
            &["verify", "", "setup.exe.sigstore.json", "0.1.6"],
            &["verify", "setup.exe", "", "0.1.6"],
            &["verify", "setup.exe", "setup.exe.sigstore.json", ""],
            &[&complete[..], &["extra"]].concat(),
        ] {
            assert_eq!(run(args, 0), invalid, "{args:?}");
        }
        assert!(invalid.is_err());
    }

    #[test]
    fn visible_launch_errors_are_distinct_from_failures_inside_subcommands() {
        use openut::early_error::Scene;
        for (args, scene) in [
            (vec!["--bogus"], Scene::Arguments),
            (vec!["unknown-command"], Scene::Arguments),
            (vec!["--versoin"], Scene::Arguments),
            (vec!["unrecognized-command"], Scene::Arguments),
            (vec!["--version", "extra"], Scene::Arguments),
            (vec!["--try"], Scene::RemovedTry),
            (vec!["run", "--try", "MVP"], Scene::RemovedTry),
            (
                vec!["run", "--try", "K4", "--try", "MVP"],
                Scene::RemovedTry,
            ),
            (vec!["run", "--bogus"], Scene::Subcommand),
            (vec!["driver", "unknown-action"], Scene::Subcommand),
            (vec!["installer"], Scene::Subcommand),
            (vec!["installer", "prepare"], Scene::Subcommand),
            (vec!["installer", "uninstall", "extra"], Scene::Subcommand),
            (vec!["motion"], Scene::Subcommand),
            (vec!["motion", "unknown-action"], Scene::Subcommand),
            (
                vec!["motion", "summary", "synthetic-private-missing-record"],
                Scene::Subcommand,
            ),
            (vec!["replay"], Scene::Subcommand),
            (
                vec!["replay", "synthetic-private-missing-record"],
                Scene::Subcommand,
            ),
        ] {
            let error = dispatch_checked(args.into_iter().map(OsString::from)).unwrap_err();
            assert_eq!(error.scene, scene);
            assert!(
                !error
                    .line
                    .message(Language::Ja)
                    .contains("synthetic-private-missing-record")
            );
            let context = openut::early_error::Context {
                scene: error.scene,
                autostart: false,
                desktop: Default::default(),
                restarted: false,
                updated: false,
            };
            assert_eq!(
                openut::early_error::message(Language::Ja, context, &error.line),
                match scene {
                    Scene::Arguments => Some(format!(
                        "起動の引数が正しくありません\n{}",
                        error.line.message(Language::Ja)
                    )),
                    Scene::RemovedTry => Some(TRY_REMOVED.to_owned()),
                    Scene::Subcommand => None,
                    Scene::Desktop => unreachable!(),
                }
            );
        }
        for args in [
            vec!["--autostart", "--autostart"],
            vec!["--log-watch", "--record"],
        ] {
            let error = desktop_request(&mut args.into_iter().map(OsString::from).peekable())
                .err()
                .unwrap();
            assert_eq!(argument_error(error).scene, Scene::Arguments);
        }
    }

    #[test]
    fn desktop_defaults_to_integrated_and_autostart_keeps_all_other_options() {
        let mut empty = std::iter::empty().peekable();
        let Some(DesktopRequest::Integrated(options)) = desktop_request(&mut empty).unwrap() else {
            panic!("an argument-free launch must open the integrated desktop");
        };
        assert!(options.integrated);
        assert!(!options.autostart);
        assert!(!options.record);
        assert!(options.config_path.is_none());

        for args in [
            ["--autostart", "--record", "--config", "synthetic-run.toml"],
            ["--record", "--config", "synthetic-run.toml", "--autostart"],
            ["--config", "synthetic-run.toml", "--autostart", "--record"],
        ] {
            let mut args = args.map(OsString::from).into_iter().peekable();
            let Some(DesktopRequest::Integrated(options)) = desktop_request(&mut args).unwrap()
            else {
                panic!("integrated flags must not select log watching");
            };
            assert!(options.integrated && options.autostart && options.record);
            assert_eq!(
                options.config_path,
                Some(PathBuf::from("synthetic-run.toml"))
            );
            assert!(args.peek().is_none());
        }
    }

    #[test]
    fn only_installed_integrated_and_log_watch_launches_set_the_process_id() {
        for (input, desktop) in [
            (vec![], true),
            (vec!["--autostart"], true),
            (vec!["--record", "--config", "synthetic-run.toml"], true),
            (vec!["--log-watch"], true),
            (vec!["run"], false),
            (vec!["watch"], false),
            (vec!["driver", "status"], false),
            (vec!["installer", "prepare", "C:\\Synthetic\\OpenUT"], false),
            (vec!["--version"], false),
            (vec!["--help"], false),
        ] {
            let request =
                desktop_request(&mut input.into_iter().map(OsString::from).peekable()).unwrap();
            assert_eq!(use_process_app_id(request.as_ref(), true), desktop);
            assert!(!use_process_app_id(request.as_ref(), false));
        }
    }

    #[test]
    fn log_watch_is_explicit_and_exclusive() {
        let mut args = [OsString::from("--log-watch")].into_iter().peekable();
        assert!(matches!(
            desktop_request(&mut args),
            Ok(Some(DesktopRequest::LogWatch))
        ));
        for input in [
            vec!["--log-watch", "--autostart"],
            vec!["--record", "--log-watch"],
            vec!["--config", "synthetic.toml", "--log-watch"],
            vec!["--log-watch", "--log-watch"],
        ] {
            let mut args = input.into_iter().map(OsString::from).peekable();
            assert_eq!(
                desktop_request(&mut args)
                    .err()
                    .map(|failure| failure.message(Language::Ja).into_owned()),
                Some(DESKTOP_USAGE.to_owned())
            );
        }
    }

    #[test]
    fn desktop_rejects_duplicate_unknown_and_incomplete_options_before_opening_anything() {
        for input in [
            vec!["--autostart", "--autostart"],
            vec!["--record", "--record"],
            vec!["--config", "a.toml", "--config", "b.toml"],
            vec!["--config"],
            vec!["--config", "--record"],
            vec!["--config", "--updated-from", "0.1.0", "synthetic.toml"],
            vec!["--autostart", "--unknown"],
            vec!["--record", "extra"],
        ] {
            let mut args = input.into_iter().map(OsString::from).peekable();
            assert_eq!(
                desktop_request(&mut args)
                    .err()
                    .map(|failure| failure.message(Language::Ja).into_owned()),
                Some(DESKTOP_USAGE.to_owned())
            );
        }
        let mut command = ["run", "--record"]
            .map(OsString::from)
            .into_iter()
            .peekable();
        assert!(matches!(desktop_request(&mut command), Ok(None)));
        assert_eq!(command.next().as_deref(), Some(std::ffi::OsStr::new("run")));
        let options = parse_run(command).unwrap().unwrap();
        assert!(!options.integrated && !options.autostart);
        assert!(options.record);
    }

    #[test]
    fn console_run_is_read_only_and_preserves_recording_and_configuration() {
        for input in [
            vec![],
            vec!["--record"],
            vec!["--config", "synthetic-run.toml", "--record"],
            vec!["--record", "--config", "synthetic-run.toml"],
        ] {
            let expected_record = input.contains(&"--record");
            let expected_path = input.contains(&"--config");
            let options = parse_run(input.into_iter().map(OsString::from))
                .unwrap()
                .unwrap();
            assert!(!options.integrated && !options.autostart);
            assert_eq!(options.record, expected_record);
            assert_eq!(options.config_path.is_some(), expected_path);
        }
        for input in [
            vec!["--autostart"],
            vec!["--log-watch"],
            vec!["--record", "--record"],
            vec!["--config", "a.toml", "--config", "b.toml"],
            vec!["--unknown"],
        ] {
            assert_eq!(
                parse_run(input.into_iter().map(OsString::from))
                    .err()
                    .map(|failure| failure.message(Language::Ja).into_owned()),
                Some(RUN_USAGE.to_owned())
            );
        }
    }

    #[test]
    fn removed_trial_flags_have_the_approved_message_in_desktop_and_console_requests() {
        for input in [
            vec!["--try"],
            vec!["--try", "MVP"],
            vec!["--autostart", "--try", "K4"],
            vec!["--record", "--try", "unknown"],
        ] {
            let mut args = input.into_iter().map(OsString::from).peekable();
            assert_eq!(
                desktop_request(&mut args)
                    .err()
                    .map(|failure| failure.message(Language::Ja).into_owned()),
                Some(TRY_REMOVED.to_owned())
            );
        }
        for input in [
            vec!["--try"],
            vec!["--try", "MVP"],
            vec!["--record", "--try", "K6"],
        ] {
            assert_eq!(
                parse_run(input.into_iter().map(OsString::from))
                    .err()
                    .map(|failure| failure.message(Language::Ja).into_owned()),
                Some(TRY_REMOVED.to_owned())
            );
        }
        assert_eq!(
            dispatch(["--try", "MVP"].map(OsString::from).into_iter()),
            Err(TRY_REMOVED.to_owned())
        );
        assert_eq!(
            dispatch(["run", "--try", "MVP"].map(OsString::from).into_iter()),
            Err(TRY_REMOVED.to_owned())
        );
    }

    #[test]
    fn explicit_run_and_desktop_startup_use_separate_entry_points() {
        for flags in [
            vec![],
            vec!["--record"],
            vec!["--config", "synthetic-run.toml"],
            vec!["--record", "--config", "synthetic-run.toml"],
        ] {
            let mut desktop = flags.iter().copied().map(OsString::from).peekable();
            let Some(DesktopRequest::Integrated(gui)) = desktop_request(&mut desktop).unwrap()
            else {
                panic!("expected the guarded desktop entry");
            };
            assert!(gui.integrated);

            let mut console = std::iter::once("run")
                .chain(flags.iter().copied())
                .map(OsString::from)
                .peekable();
            assert!(matches!(desktop_request(&mut console), Ok(None)));
            assert_eq!(console.next().as_deref(), Some(std::ffi::OsStr::new("run")));
            let cli = parse_run(console).unwrap().unwrap();
            assert!(!cli.integrated && !cli.autostart);
            assert_eq!(cli.record, gui.record);
            assert_eq!(cli.config_path, gui.config_path);
        }
    }

    #[test]
    fn calibration_replay_validates_arguments_before_opening_the_file() {
        for args in [
            vec![],
            vec!["--help", "synthetic.json"],
            vec!["synthetic.json", "--unknown"],
            vec!["synthetic.json", "--min-correlation"],
            vec!["synthetic.json", "--min-correlation", "1.1"],
            vec!["synthetic.json", "--min-correlation", "NaN"],
            vec!["synthetic.json", "--max-position-rms-m", "-1"],
            vec!["synthetic.json", "--max-position-rms-m", "inf"],
            vec!["synthetic.json", "--known-axis-group", "+x+x+z"],
            vec!["synthetic.json", "--scale-observability-min-m", "-0.01"],
            vec!["synthetic.json", "--theta-orientation-weight", "-1"],
            vec!["synthetic.json", "--theta-orientation-weight", "NaN"],
            vec!["synthetic.json", "--theta-orientation-weight", "inf"],
            vec!["synthetic.json", "--fine-offset-ms", "-1"],
            vec!["synthetic.json", "--orientation-offset-ms", "0.5"],
            vec!["synthetic.json", "--scale-se-max", "-0.01"],
            vec!["synthetic.json", "--scale-se-max", "NaN"],
            vec!["synthetic.json", "--scale-se-max", "inf"],
            vec!["synthetic.json", "--scale-jackknife-blocks", "-1"],
            vec!["synthetic.json", "--scale-jackknife-blocks", "2.5"],
            vec!["synthetic.json", "--scale-prior-center", "0.849999"],
            vec!["synthetic.json", "--scale-prior-center", "1.150001"],
            vec!["synthetic.json", "--scale-prior-center", "NaN"],
            vec!["synthetic.json", "--scale-prior-center", "inf"],
            vec!["synthetic.json", "--scale-prior-sd", "-0.01"],
            vec!["synthetic.json", "--scale-prior-sd", "NaN"],
            vec!["synthetic.json", "--scale-prior-sd", "inf"],
            vec!["synthetic.json", "--scale-se-inflation", "0.999"],
            vec!["synthetic.json", "--scale-se-inflation", "NaN"],
            vec!["synthetic.json", "--scale-se-inflation", "inf"],
            vec!["synthetic.json", "--scale-se-floor", "-0.01"],
            vec!["synthetic.json", "--scale-se-floor", "NaN"],
            vec!["synthetic.json", "--scale-se-floor", "inf"],
            vec!["synthetic.json", "--transform-from", ""],
            vec!["synthetic.json", "--transform-from", "--compare-with"],
            vec![
                "synthetic.json",
                "--compare-with",
                "other.json",
                "--compare-with",
                "duplicate.json",
            ],
            vec!["synthetic.json", "--scale-hac-lag", "-1"],
            vec!["synthetic.json", "--scale-hac-lag", "0.5"],
            vec!["synthetic.json", "--scale-hac-lag", "18446744073709551616"],
            vec![
                "synthetic.json",
                "--scale-jackknife-blocks",
                "18446744073709551616",
            ],
            vec!["synthetic.json", "--required-duration-ms", "0"],
            vec!["synthetic.json", "--speed-window-ms", "-1"],
            vec!["synthetic.json", "--timeout-ms", "18446744073709551616"],
            vec![
                "synthetic.json",
                "--min-correlation",
                "0.8",
                "--min-correlation",
                "0.9",
            ],
        ] {
            let mut out = Vec::new();
            assert_eq!(
                run_calib_replay(args.into_iter().map(OsString::from), &mut out),
                Err(CALIB_REPLAY_USAGE.to_owned())
            );
            assert!(out.is_empty());
        }

        let mut out = Vec::new();
        run_calib_replay([OsString::from("--help")].into_iter(), &mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("{CALIB_REPLAY_USAGE}\n{CALIB_REPLAY_OPTIONS}\n")
        );

        let parsed = parse_calib_replay(
            [
                "--",
                "-synthetic.json",
                "--min-correlation",
                "0.75",
                "--max-position-rms-m",
                "0.025",
                "--known-axis-group",
                "+x+y+z",
                "--scale-observability-min-m",
                "0",
                "--required-duration-ms",
                "2500",
                "--theta-orientation-weight",
                "0",
                "--fine-offset-ms",
                "2",
                "--orientation-offset-ms",
                "7",
                "--scale-se-max",
                "0.02",
                "--scale-jackknife-blocks",
                "8",
                "--scale-prior-center",
                "1.065",
                "--scale-prior-sd",
                "0.04",
                "--scale-se-inflation",
                "1.5",
                "--scale-se-floor",
                "0.015",
                "--scale-hac-lag",
                "4",
            ]
            .into_iter()
            .map(OsString::from),
        )
        .unwrap()
        .unwrap();
        assert_eq!(parsed.path, Path::new("-synthetic.json"));
        let mut config = CalibrationFlowConfig::default();
        for change in parsed.overrides {
            change(&mut config);
        }
        assert_eq!(config.fit.min_correlation, 0.75);
        assert_eq!(config.fit.max_position_rms_m, 0.025);
        assert_eq!(config.fit.known_axis_group, Some(AxisMap::IDENTITY.group()));
        assert_eq!(config.fit.scale_observability_min_m, 0.0);
        assert_eq!(config.fit.theta_orientation_weight, 0.0);
        assert_eq!(config.fit.fine_offset_ms, 2);
        assert_eq!(config.fit.orientation_offset_ms, 7);
        assert_eq!(config.fit.scale_se_max, 0.02);
        assert_eq!(config.fit.scale_jackknife_blocks, 8);
        assert_eq!(config.fit.scale_prior_center, 1.065);
        assert_eq!(config.fit.scale_prior_sd, 0.04);
        assert_eq!(config.fit.scale_se_inflation, 1.5);
        assert_eq!(config.fit.scale_se_floor, 0.015);
        assert_eq!(config.fit.scale_hac_lag, 4);
        assert_eq!(
            config.fit.count.required_duration,
            Duration::from_millis(2500)
        );
        replay_override("--known-axis-group", "none").unwrap()(&mut config);
        assert_eq!(config.fit.known_axis_group, None);
        for (flag, value) in [
            ("--scale-prior-sd", "0"),
            ("--scale-se-inflation", "1"),
            ("--scale-se-floor", "0"),
            ("--scale-hac-lag", "0"),
        ] {
            replay_override(flag, value).unwrap()(&mut config);
        }
        assert_eq!(config.fit.scale_prior_sd, 0.0);
        assert_eq!(config.fit.scale_se_inflation, 1.0);
        assert_eq!(config.fit.scale_se_floor, 0.0);
        assert_eq!(config.fit.scale_hac_lag, 0);
        for center in ["0.85", "1.15"] {
            replay_override("--scale-prior-center", center).unwrap()(&mut config);
            assert_eq!(
                config.fit.scale_prior_center,
                center.parse::<f64>().unwrap()
            );
        }
    }

    #[test]
    fn calibration_replay_preserves_recorded_prior_source_and_reports_explicit_overrides() {
        let directory = env::temp_dir().join(format!(
            "openut-history-cli-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        fs::create_dir(&directory).unwrap();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/calib-synthetic/scale-107-accel.json");
        let mut trace = calib_attempt::read(&fixture).unwrap();
        trace.config.fit.scale_method = ScaleMethod::Staged;
        trace.config.fit.scale_estimator = ScaleEstimator::Accel;
        trace.config.fit.scale_prior_center = 1.065;
        trace.config.fit.scale_prior_sd = 0.03;
        trace.diagnostics = Some(openut::calib_flow::AttemptDiagnostics {
            fit: Some(openut_space::calib::FigureEightDiagnostics {
                scale_prior_source: Some(openut_space::calib::ScalePriorSource::History),
                scale_history_count: Some(6),
                ..Default::default()
            }),
            ..Default::default()
        });
        calib_attempt::write(&directory, &trace).unwrap();
        let path = fs::read_dir(&directory)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let mut out = Vec::new();
        run_calib_replay([path.clone().into_os_string()].into_iter(), &mut out).unwrap();
        assert!(
            String::from_utf8(out).unwrap().contains(
                "scale_prior center 1.065000 sd 0.030000 source history history_count 6\n"
            )
        );
        let fit = trace.diagnostics.as_mut().unwrap().fit.as_mut().unwrap();
        fit.scale_prior_source = Some(openut_space::calib::ScalePriorSource::MapChanged);
        fit.scale_history_map_check = Some(openut_space::calib::ScaleHistoryMapCheck {
            changed: true,
            reason: Some(openut_space::calib::ScaleHistoryMapReason::Distance),
            hand_distance_m: Some(0.412),
            ..openut_space::calib::ScaleHistoryMapCheck::default()
        });
        fs::write(&path, calib_attempt::to_bytes(&trace).unwrap()).unwrap();
        let mut out = Vec::new();
        run_calib_replay([path.clone().into_os_string()].into_iter(), &mut out).unwrap();
        let output = String::from_utf8(out).unwrap();
        assert!(output.contains("source map_changed history_count 6\n"));
        assert!(output.contains(
            "scale_history_map_check changed true reason distance hand_distance_m 0.412000\n"
        ));
        let mut out = Vec::new();
        run_calib_replay(
            [
                path.clone().into_os_string(),
                OsString::from("--scale-prior-center"),
                OsString::from("1.04"),
            ]
            .into_iter(),
            &mut out,
        )
        .unwrap();
        let output = String::from_utf8(out).unwrap();
        assert!(
            output.contains(
                "scale_prior center 1.040000 sd 0.030000 source disabled history_count 0\n"
            )
        );
        assert!(!output.contains("scale_history_map_check"));
        let mut out = Vec::new();
        run_calib_replay(
            [
                path.clone().into_os_string(),
                OsString::from("--theta-orientation-weight"),
                OsString::from("3.01"),
            ]
            .into_iter(),
            &mut out,
        )
        .unwrap();
        assert!(
            !String::from_utf8(out)
                .unwrap()
                .contains("scale_history_map_check")
        );
        for (option, value) in [("--scale-method", "joint"), ("--fix-scale", "true")] {
            let mut out = Vec::new();
            run_calib_replay(
                [
                    path.clone().into_os_string(),
                    OsString::from(option),
                    OsString::from(value),
                ]
                .into_iter(),
                &mut out,
            )
            .unwrap();
            let output = String::from_utf8(out).unwrap();
            assert!(output.contains("source disabled history_count 0\n"));
            assert!(!output.contains("source history history_count"));
            assert!(!output.contains("scale_history_map_check"));
        }
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn calibration_replay_error_omits_the_input_path() {
        let mut out = Vec::new();
        let missing = Path::new("synthetic-private-test-folder").join("synthetic-attempt.json");
        let error = run_calib_replay([missing.into_os_string()].into_iter(), &mut out).unwrap_err();
        assert!(error.starts_with("キャリブレーションの試行を読み込めませんでした"));
        assert!(!error.contains("synthetic-private-test-folder"));
        assert!(out.is_empty());
    }

    #[test]
    fn calibration_replay_warns_and_uses_six_blocks_for_zero_or_one() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/calib-attempts/2026-12-01-grip-slipped.json");
        for blocks in ["0", "1"] {
            let args = [
                fixture.clone().into_os_string(),
                "--scale-jackknife-blocks".into(),
                blocks.into(),
                "--timeout-ms".into(),
                "1".into(),
            ];
            let mut out = Vec::new();
            run_calib_replay(args.into_iter(), &mut out).unwrap();
            let out = String::from_utf8(out).unwrap();
            assert_eq!(out.matches("既定の 6 を使います").count(), 1);
            assert!(!out.contains("grip-slipped.json"));
        }
    }

    #[test]
    fn malformed_subcommands_stop_before_opening_hardware_or_registering() {
        for args in [
            ["run", "--config", "--unknown"],
            ["run", "extra", "argument"],
        ] {
            assert_eq!(
                dispatch(args.into_iter().map(OsString::from)),
                Err(RUN_USAGE.to_owned())
            );
        }
        for args in [
            ["driver", "register", "extra"],
            ["driver", "unregister", "extra"],
            ["driver", "hub-off", "extra"],
            ["driver", "hub-on", "extra"],
            ["driver", "status", "extra"],
            ["driver", "--help", "extra"],
        ] {
            assert_eq!(
                dispatch(args.into_iter().map(OsString::from)),
                Err(DRIVER_USAGE.to_owned())
            );
        }
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn run_rejects_non_unicode_arguments_before_entering_the_runtime() {
        #[cfg(unix)]
        let invalid = {
            use std::os::unix::ffi::OsStringExt;
            OsString::from_vec(vec![0xff])
        };
        #[cfg(windows)]
        let invalid = {
            use std::os::windows::ffi::OsStringExt;
            OsString::from_wide(&[0xd800])
        };

        for tail in [
            vec![invalid.clone()],
            vec![invalid.clone(), OsString::from("extra")],
            vec![OsString::from("--config"), invalid],
        ] {
            let args = std::iter::once(OsString::from("run")).chain(tail);
            assert_eq!(dispatch(args), Err(RUN_USAGE.to_owned()));
        }
    }

    #[test]
    fn acceleration_replay_rejects_invalid_values_before_opening_the_recording() {
        for (flag, value) in [
            ("--scale-estimator", "future"),
            ("--scale-estimator", "Accel"),
            ("--accel-half-window-ms", "0"),
            ("--accel-half-window-ms", "49"),
            ("--accel-half-window-ms", "501"),
            ("--accel-half-window-ms", "150.0"),
            ("--accel-poly-order", "1"),
            ("--accel-poly-order", "4"),
            ("--accel-min-fraction", "0"),
            ("--accel-min-fraction", "-0.1"),
            ("--accel-min-fraction", "1.0001"),
            ("--accel-min-fraction", "NaN"),
            ("--accel-min-fraction", "inf"),
            ("--accel-min-samples", "0"),
            ("--accel-min-samples", "-1"),
            ("--accel-min-samples", "60.5"),
            ("--accel-beta-min", "NaN"),
            ("--accel-beta-max", "inf"),
            ("--accel-beta-min", "-inf"),
            ("--accel-beta-max", "unknown"),
        ] {
            let mut out = Vec::new();
            assert_eq!(
                run_calib_replay(
                    ["not-opened.json", flag, value]
                        .map(OsString::from)
                        .into_iter(),
                    &mut out
                ),
                Err(CALIB_REPLAY_USAGE.to_owned()),
                "{flag} {value}"
            );
            assert!(out.is_empty());
        }
        for (minimum, maximum) in [("0.008", "0.008"), ("0.009", "0.008")] {
            let mut out = Vec::new();
            assert_eq!(
                run_calib_replay(
                    [
                        "not-opened.json",
                        "--accel-beta-min",
                        minimum,
                        "--accel-beta-max",
                        maximum
                    ]
                    .map(OsString::from)
                    .into_iter(),
                    &mut out
                ),
                Err(CALIB_REPLAY_USAGE.to_owned())
            );
            assert!(out.is_empty());
        }
    }

    #[test]
    fn acceleration_replay_flags_map_to_the_recording_configuration_and_accept_boundaries() {
        let options = parse_calib_replay(
            [
                "not-opened.json",
                "--scale-estimator",
                "accel",
                "--accel-half-window-ms",
                "200",
                "--accel-poly-order",
                "2",
                "--accel-min-fraction",
                "0.9",
                "--accel-min-samples",
                "80",
                "--accel-beta-min",
                "-0.003",
                "--accel-beta-max",
                "0.009",
            ]
            .map(OsString::from)
            .into_iter(),
        )
        .unwrap()
        .unwrap();
        let mut config = CalibrationFlowConfig::default();
        for change in options.overrides {
            change(&mut config);
        }
        assert_eq!(config.fit.scale_estimator, ScaleEstimator::Accel);
        assert_eq!(config.fit.accel_half_window_ms, 200);
        assert_eq!(config.fit.accel_poly_order, 2);
        assert_eq!(config.fit.accel_min_fraction, 0.9);
        assert_eq!(config.fit.accel_min_samples, 80);
        assert_eq!(config.fit.accel_beta_min, -0.003);
        assert_eq!(config.fit.accel_beta_max, 0.009);
        assert!(config.fit.valid_acceleration_settings());
        for (flag, value) in [
            ("--scale-estimator", "static"),
            ("--accel-half-window-ms", "50"),
            ("--accel-half-window-ms", "500"),
            ("--accel-poly-order", "3"),
            ("--accel-min-fraction", "1"),
            ("--accel-min-fraction", "1e-320"),
            ("--accel-min-samples", "1"),
        ] {
            assert!(replay_override(flag, value).is_some(), "{flag} {value}");
        }
    }

    #[test]
    fn acceleration_replay_validates_beta_bounds_after_applying_a_single_override() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/calib-attempts/2026-12-01-scale-out-of-range.json");
        for (flag, value) in [
            ("--accel-beta-min", "0.008"),
            ("--accel-beta-max", "-0.004"),
        ] {
            let mut out = Vec::new();
            assert_eq!(
                run_calib_replay(
                    [
                        path.clone().into_os_string(),
                        OsString::from(flag),
                        OsString::from(value)
                    ]
                    .into_iter(),
                    &mut out
                ),
                Err(CALIB_REPLAY_USAGE.to_owned())
            );
        }
    }
}
