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

#[cfg(any(windows, test))]
use openut::autostart::DesktopLaunch;
use openut::{
    calib_attempt,
    calib_attempt_report::{write_motion_report, write_report},
    calib_flow::{CalibrationFlowConfig, replay_attempt_with_motion},
    driver_reg::{self, DriverAction},
    run,
    steamvr_settings::HubToggle,
};
use openut_anonymize::{Batch, anonymize};
use openut_hublog::decode::decode_utf16le_text;
use openut_space::{AxisMap, calib::FigureEightConfig};

#[path = "bundle_cli.rs"]
mod bundle_cli;
mod watcher;

const MAP_NAME: &str = "openut-anonymize-map.tsv";
const USAGE: &str = "openut anonymize --out-dir DIR --map-dir DIR [--pc-name NAME] LOG...";
const DESKTOP_USAGE: &str = "openut [--autostart]";
const RUN_USAGE: &str = "openut run [--config FILE] [--record] [--try K4|K5|K6|W14|MVP]";
const DRIVER_USAGE: &str = "openut driver register | openut driver unregister | openut driver hub-off | openut driver hub-on | openut driver status";
#[cfg(feature = "ui-probe")]
const UI_PROBE_USAGE: &str = "openut ui-probe";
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
  --scale-prior-sd --scale-se-inflation --scale-se-floor --scale-hac-lag";

#[cfg(any(windows, test))]
pub(crate) fn desktop_request(
    args: &mut Peekable<impl Iterator<Item = OsString>>,
) -> Result<Option<DesktopLaunch>, String> {
    match args.peek().map(OsString::as_os_str) {
        None => Ok(Some(DesktopLaunch::Manual)),
        Some(flag) if flag == "--autostart" => {
            args.next();
            if args.peek().is_some() {
                return Err(DESKTOP_USAGE.to_owned());
            }
            Ok(Some(DesktopLaunch::Autostart))
        }
        _ => Ok(None),
    }
}

pub(crate) fn dispatch(mut args: impl Iterator<Item = OsString>) -> Result<i32, String> {
    let command = args.next();
    if command.as_ref().is_some_and(|arg| arg.to_str().is_none()) {
        return Err(format!("{DESKTOP_USAGE}\nopenut --help"));
    }
    let result = match command.as_deref().and_then(std::ffi::OsStr::to_str) {
        Some("anonymize") => run_anonymize(args),
        Some("watch") => watcher::watch(args),
        Some("replay") => watcher::replay(args),
        Some("calib-replay") => run_calib_replay(args, &mut io::stdout().lock()),
        Some("bundle") => bundle_cli::run(args, &mut io::stdout().lock()),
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
            return match parse_run(args)? {
                Some(options) => dispatch_run(options),
                None => {
                    println!("{RUN_USAGE}");
                    Ok(0)
                }
            };
        }
        Some("driver") => run_driver(args),
        Some("--autostart") => {
            Err("Windowsの起動時に起動する機能はWindowsで利用できます。".to_owned())
        }
        Some("--help" | "-h") | None => {
            println!(
                "OpenUT {}\n{DESKTOP_USAGE}\n{RUN_USAGE}\n{DRIVER_USAGE}\n{USAGE}\n{}\n{}\n{}\n{CALIB_REPLAY_USAGE}",
                openut::VERSION,
                watcher::WATCH_USAGE,
                watcher::REPLAY_USAGE,
                watcher::SUMMARIZE_USAGE,
            );
            #[cfg(feature = "ui-probe")]
            println!("{UI_PROBE_USAGE}");
            println!("{}", bundle_cli::USAGE);
            println!("{}", openut::pose_compare::USAGE);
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

fn dispatch_run(options: run::RunOptions) -> Result<i32, String> {
    #[cfg(all(windows, feature = "unverified-commands"))]
    let trial_ui: Option<RunHandler> = Some(crate::ui::run_trial);
    #[cfg(not(all(windows, feature = "unverified-commands")))]
    let trial_ui = None;
    dispatch_run_with(options, trial_ui, run::run_with_options)
}

type RunHandler = fn(run::RunOptions) -> Result<i32, String>;

fn dispatch_run_with(
    options: run::RunOptions,
    trial_ui: Option<RunHandler>,
    fallback: fn(run::RunOptions) -> Result<(), String>,
) -> Result<i32, String> {
    if options.trial.is_some()
        && let Some(trial_ui) = trial_ui
    {
        return trial_ui(options);
    }
    fallback(options).map(|()| 0)
}

fn parse_run(args: impl Iterator<Item = OsString>) -> Result<Option<run::RunOptions>, String> {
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
            Err(RUN_USAGE.to_owned())
        };
    }
    let mut options = run::RunOptions::default();
    while let Some(flag) = args.next() {
        match flag.to_str() {
            Some("--config") if options.config_path.is_none() => {
                let path = run_value(args.next())?;
                options.config_path = Some(path.into());
            }
            Some("--record") if !options.record => options.record = true,
            Some("--try") if options.trial.is_none() => {
                options.trial = Some(match run_value(args.next())?.to_str() {
                    Some("K4") => run::Trial::K4,
                    Some("K5") => run::Trial::K5,
                    Some("K6") => run::Trial::K6,
                    Some("W14") => run::Trial::W14,
                    Some("MVP") => run::Trial::Mvp,
                    _ => return Err("この版で試せるのは K4、K5、K6、W14、MVP です。".to_owned()),
                });
            }
            _ => return Err(RUN_USAGE.to_owned()),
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

type ReplayOverride = Box<dyn FnOnce(&mut CalibrationFlowConfig)>;

struct CalibReplayOptions {
    path: PathBuf,
    overrides: Vec<ReplayOverride>,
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
    };
    let mut seen = BTreeSet::new();
    while let Some(flag) = args.next() {
        let value = args.next().ok_or_else(usage)?;
        let change = replay_override(
            flag.to_str().ok_or_else(usage)?,
            value.to_str().ok_or_else(usage)?,
        )
        .ok_or_else(usage)?;
        if !seen.insert(flag) {
            return Err(usage());
        }
        options.overrides.push(change);
    }
    Ok(Some(options))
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
    let (trace, used_defaults) = calib_attempt::read_with_refinement_defaults(&options.path)
        .map_err(|error| {
            format!(
                "キャリブレーションの試行を読み込めませんでした（{}）。",
                error.kind()
            )
        })?;
    if used_defaults {
        writeln!(
            out,
            "仕上げの設定が未記録のため、その項目には現在の既定値を使います（コマンドの指定があれば優先）。"
        )
        .map_err(calib_output_error)?;
    }
    let mut config = trace.config.clone();
    for change in options.overrides {
        change(&mut config);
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
    let (attempt, motion) = replay_attempt_with_motion(&trace, config)
        .ok_or_else(|| "記録されたキャリブレーションの試行を再生できませんでした。".to_owned())?;
    write_report(out, &attempt).map_err(calib_output_error)?;
    write_motion_report(out, motion.as_ref()).map_err(calib_output_error)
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

    #[test]
    fn desktop_autostart_can_only_be_the_entire_request() {
        let mut manual = std::iter::empty().peekable();
        assert_eq!(
            desktop_request(&mut manual),
            Ok(Some(DesktopLaunch::Manual))
        );

        let mut auto = [OsString::from("--autostart")].into_iter().peekable();
        assert_eq!(
            desktop_request(&mut auto),
            Ok(Some(DesktopLaunch::Autostart))
        );
        assert!(auto.peek().is_none());

        for trial in ["K4", "K5", "K6", "W14", "MVP"] {
            let mut combined = ["--autostart", "--try", trial]
                .map(OsString::from)
                .into_iter()
                .peekable();
            assert_eq!(
                desktop_request(&mut combined),
                Err(DESKTOP_USAGE.to_owned())
            );
        }

        let mut run = ["run", "--autostart"]
            .map(OsString::from)
            .into_iter()
            .peekable();
        assert_eq!(desktop_request(&mut run), Ok(None));
        assert_eq!(run.next().as_deref(), Some(std::ffi::OsStr::new("run")));
        assert!(parse_run(run).is_err());
    }

    #[test]
    fn run_parses_recording_and_trial_independently_of_option_order() {
        let options = parse_run(
            ["--record", "--try", "K4", "--config", "run.toml"]
                .into_iter()
                .map(OsString::from),
        )
        .unwrap()
        .unwrap();
        assert_eq!(options.trial, Some(run::Trial::K4));
        assert!(options.record);
        assert_eq!(options.config_path, Some(PathBuf::from("run.toml")));
        let read_only = parse_run(["--record"].into_iter().map(OsString::from))
            .unwrap()
            .unwrap();
        assert_eq!(read_only.trial, None);
        let setup = parse_run(["--try", "K6", "--record"].into_iter().map(OsString::from))
            .unwrap()
            .unwrap();
        assert_eq!(setup.trial, Some(run::Trial::K6));
        assert!(setup.record);
        assert!(
            parse_run(
                ["--try", "K4", "--try", "K6"]
                    .into_iter()
                    .map(OsString::from)
            )
            .is_err()
        );
    }

    #[test]
    fn run_rejects_other_trial_names_before_opening_the_runtime() {
        let args = ["run", "--try", "K7"].into_iter().map(OsString::from);
        assert_eq!(
            dispatch(args),
            Err("この版で試せるのは K4、K5、K6、W14、MVP です。".to_owned())
        );
    }

    #[test]
    fn mvp_is_one_explicit_scope_and_every_second_trial_is_rejected() {
        for args in [
            ["--record", "--try", "MVP", "--config", "run.toml"],
            ["--config", "run.toml", "--try", "MVP", "--record"],
        ] {
            let options = parse_run(args.map(OsString::from).into_iter())
                .unwrap()
                .unwrap();
            assert_eq!(options.trial, Some(run::Trial::Mvp));
            assert!(options.record);
            assert_eq!(options.config_path, Some(PathBuf::from("run.toml")));
        }
        for first in ["K4", "K5", "K6", "W14", "MVP"] {
            for second in ["K4", "K5", "K6", "W14", "MVP"] {
                let result = parse_run(
                    ["--try", first, "--try", second]
                        .map(OsString::from)
                        .into_iter(),
                );
                assert_eq!(
                    result.err(),
                    Some(RUN_USAGE.to_owned()),
                    "{first} + {second}"
                );
            }
        }
    }

    #[test]
    fn every_trial_uses_one_ui_callback_and_preserves_all_run_options() {
        fn check_options(options: &run::RunOptions) {
            assert!(options.record);
            assert_eq!(
                options.config_path,
                Some(PathBuf::from("synthetic-run.toml"))
            );
        }
        fn trial_ui(options: run::RunOptions) -> Result<i32, String> {
            check_options(&options);
            Err(format!("ui:{}", options.trial.unwrap().as_str()))
        }
        fn fallback(options: run::RunOptions) -> Result<(), String> {
            check_options(&options);
            Err(format!(
                "fallback:{}",
                options.trial.map_or("off", run::Trial::as_str)
            ))
        }
        for trial in [
            Some(run::Trial::K4),
            Some(run::Trial::K5),
            Some(run::Trial::K6),
            Some(run::Trial::W14),
            Some(run::Trial::Mvp),
            None,
        ] {
            let options = || run::RunOptions {
                config_path: Some(PathBuf::from("synthetic-run.toml")),
                record: true,
                trial,
            };
            let expected = trial.map_or_else(
                || "fallback:off".to_owned(),
                |trial| format!("ui:{}", trial.as_str()),
            );
            assert_eq!(
                dispatch_run_with(options(), Some(trial_ui), fallback),
                Err(expected)
            );
            assert_eq!(
                dispatch_run_with(options(), None, fallback),
                Err(format!(
                    "fallback:{}",
                    trial.map_or("off", run::Trial::as_str)
                )),
            );
        }
    }

    #[test]
    fn a_restarted_childs_exit_code_is_not_replaced_with_success() {
        fn restarted(_: run::RunOptions) -> Result<i32, String> {
            Ok(openut_runtime::exit::RESTART_EXIT)
        }
        fn child_failed(_: run::RunOptions) -> Result<i32, String> {
            Ok(1234)
        }
        fn fallback(_: run::RunOptions) -> Result<(), String> {
            Ok(())
        }
        let options = || run::RunOptions {
            trial: Some(run::Trial::K5),
            ..Default::default()
        };
        assert_eq!(
            dispatch_run_with(options(), Some(restarted), fallback),
            Ok(75)
        );
        assert_eq!(
            dispatch_run_with(options(), Some(child_failed), fallback),
            Ok(1234)
        );
        assert_eq!(dispatch_run_with(options(), None, fallback), Ok(0));
    }

    #[test]
    fn k5_is_explicit_and_cannot_be_combined_with_another_trial() {
        let k5 = parse_run(["--try", "K5", "--record"].into_iter().map(OsString::from))
            .unwrap()
            .unwrap();
        assert_eq!(k5.trial, Some(run::Trial::K5));
        assert!(k5.record);
        for other_trial in ["K4", "K6", "W14", "MVP"] {
            let both = ["--try", "K5", "--try", other_trial]
                .into_iter()
                .map(OsString::from);
            assert!(parse_run(both).is_err());
        }
    }

    #[test]
    fn w14_is_explicit_and_preserves_recording_and_config() {
        let options = parse_run(
            ["--try", "W14", "--config", "run.toml", "--record"]
                .into_iter()
                .map(OsString::from),
        )
        .unwrap()
        .unwrap();
        assert_eq!(options.trial, Some(run::Trial::W14));
        assert_eq!(options.config_path, Some(PathBuf::from("run.toml")));
        assert!(options.record);
        for other in ["K4", "K5", "K6", "W14", "MVP"] {
            assert!(
                parse_run(
                    ["--try", "W14", "--try", other]
                        .map(OsString::from)
                        .into_iter()
                )
                .is_err()
            );
        }
    }

    #[cfg(not(feature = "unverified-commands"))]
    #[test]
    fn default_build_refuses_trial_even_if_recording_is_requested() {
        for (trial, expected) in [
            ("K4", run::TRIAL_UNAVAILABLE),
            ("K5", run::PAIRING_TRIAL_UNAVAILABLE),
            ("K6", run::SETUP_TRIAL_UNAVAILABLE),
            ("W14", run::POWER_TRIAL_UNAVAILABLE),
            ("MVP", run::MVP_TRIAL_UNAVAILABLE),
        ] {
            let args = ["run", "--try", trial, "--record"]
                .into_iter()
                .map(OsString::from);
            assert_eq!(dispatch(args), Err(expected.to_owned()));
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
            vec!["synthetic.json", "--scale-prior-sd", "-0.01"],
            vec!["synthetic.json", "--scale-prior-sd", "NaN"],
            vec!["synthetic.json", "--scale-prior-sd", "inf"],
            vec!["synthetic.json", "--scale-se-inflation", "0.999"],
            vec!["synthetic.json", "--scale-se-inflation", "NaN"],
            vec!["synthetic.json", "--scale-se-inflation", "inf"],
            vec!["synthetic.json", "--scale-se-floor", "-0.01"],
            vec!["synthetic.json", "--scale-se-floor", "NaN"],
            vec!["synthetic.json", "--scale-se-floor", "inf"],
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
}
