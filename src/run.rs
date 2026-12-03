//! Read-only tracker pipeline and its Windows runtime.

use std::path::PathBuf;

#[cfg(windows)]
mod calibration;
#[cfg(any(windows, test))]
mod capture;
#[cfg(any(windows, test))]
mod display;
pub mod frequency;
#[cfg(any(windows, test))]
mod hub_status;
#[cfg(any(windows, test))]
mod k4;
#[cfg(any(test, all(windows, feature = "unverified-commands")))]
pub mod pairing_io;
pub mod pipeline;
pub mod trial_scope;
pub use trial_scope::{Trial, TrialScope};
#[cfg(all(any(windows, test), feature = "unverified-commands"))]
#[cfg_attr(not(windows), allow(dead_code))]
pub mod power_io;
#[cfg(any(windows, test))]
mod recording;
#[cfg(any(all(windows, feature = "unverified-commands"), test))]
mod send_safety;
#[cfg(feature = "unverified-commands")]
pub mod setup_cue;
#[cfg(all(any(windows, test), feature = "unverified-commands"))]
#[cfg_attr(not(windows), allow(dead_code))]
pub mod setup_io;
#[cfg(windows)]
mod stop_windows;
#[cfg(windows)]
pub(crate) use windows::AppLog;

#[derive(Default)]
pub struct RunOptions {
    pub config_path: Option<PathBuf>,
    pub record: bool,
    pub trial: Option<Trial>,
}

#[cfg(any(windows, test))]
fn effective_settings_line(
    bridge: crate::config::BridgeSettings,
    trial: Option<Trial>,
    camera_rate: crate::hub_camera_rate::CameraRate,
) -> String {
    let trial = trial.map_or("off", Trial::as_str);
    let angular_velocity = match bridge.angular_velocity {
        crate::config::AngularVelocity::Off => "off",
        crate::config::AngularVelocity::Body => "body",
    };
    format!(
        "起動時の設定　send_velocity={} angular_velocity={angular_velocity} extra_prediction_ms={} --try={trial} camera_fps={} Hz",
        bridge.send_velocity,
        bridge.extra_prediction_ms,
        camera_rate.fps(),
    )
}

pub const TRIAL_UNAVAILABLE: &str =
    "この版には、確かめる前の命令が入っていないため、K4 を試せません。";
pub const PAIRING_TRIAL_UNAVAILABLE: &str =
    "この版には、確かめる前の命令が入っていないため、K5 を試せません。";
pub const SETUP_TRIAL_UNAVAILABLE: &str =
    "この版には、確かめる前の命令が入っていないため、K6 を試せません。";
pub const POWER_TRIAL_UNAVAILABLE: &str =
    "この版には、確かめる前の命令が入っていないため、W14 を試せません。";

pub fn run(config_path: Option<PathBuf>) -> Result<(), String> {
    run_with_options(RunOptions {
        config_path,
        ..RunOptions::default()
    })
}

pub fn run_with_options(options: RunOptions) -> Result<(), String> {
    if !cfg!(feature = "unverified-commands")
        && let Some(trial) = options.trial
    {
        let notice = match trial {
            Trial::K4 => TRIAL_UNAVAILABLE,
            Trial::K5 => PAIRING_TRIAL_UNAVAILABLE,
            Trial::K6 => SETUP_TRIAL_UNAVAILABLE,
            Trial::W14 => POWER_TRIAL_UNAVAILABLE,
        };
        return Err(notice.to_owned());
    }
    #[cfg(windows)]
    {
        windows::start(options)
    }
    #[cfg(not(windows))]
    {
        let _ = options;
        Err("openut run は Windows で利用できます。".to_owned())
    }
}

#[cfg(windows)]
mod windows {
    use std::collections::hash_map::RandomState;
    use std::env;
    use std::fmt::Write as _;
    use std::fs::{self, File, OpenOptions};
    use std::hash::BuildHasher;
    use std::io::{self, IsTerminal, Write};
    use std::num::NonZeroU32;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::mpsc::RecvTimeoutError;
    #[cfg(feature = "unverified-commands")]
    use std::sync::mpsc::{self, Sender};
    use std::thread;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use openut_bridge::{DeviceEntry, MAX_DEVICES, Payload};
    use openut_core::time::{LogTime, UtcOffset};
    use openut_dongle::guard::ServerGuard;
    use openut_dongle::process_windows::ProcessList;
    use openut_dongle::record::EndReason;
    use openut_dongle::run::{Clock, Stamp};
    use openut_dongle::source_windows::DeviceList;
    #[cfg(feature = "unverified-commands")]
    use openut_dongle::source_windows::HidReportSource;
    #[cfg(feature = "unverified-commands")]
    use openut_runtime::operations::{Decision, Operation};
    #[cfg(feature = "unverified-commands")]
    use openut_runtime::pairing::{PairingAction, PairingBlock, PairingInput};
    #[cfg(feature = "unverified-commands")]
    use openut_runtime::setup::Failure;

    use super::Trial;
    use super::calibration::CalibrationRuntime;
    use super::capture::{CaptureItem, capture_prepared, drain_after_stop};
    use super::display::{TrackingDisplay, input::TrackerEvents};
    use super::frequency::FrequencySettings;
    use super::hub_status::HubStatus;
    use super::k4::K4Transport;
    #[cfg(feature = "unverified-commands")]
    use super::pairing_io::{PairingRuntime, PairingSource, Tick, publish_display};
    use super::pipeline::Pipeline;
    #[cfg(feature = "unverified-commands")]
    use super::power_io::{PowerRuntime, PowerSnapshot, PowerUiRuntime};
    use super::recording::{PRIVATE_RECORDING_NOTICE, RECORDING_LIMIT_NOTICE, Recording};
    #[cfg(feature = "unverified-commands")]
    use super::send_safety::{
        SafetyReason, SendSafety, missing_dongle_reason, monitor, operation_gate, operation_state,
        pairing_allowed, pairing_block, power_allowed, power_block, setup_block,
        setup_restart_required,
    };
    #[cfg(feature = "unverified-commands")]
    use super::setup_io::{
        SetupAction, SetupRuntime, SetupSnapshot, SetupStartError, SetupUiRuntime, probe_source,
        waiting_for_tracker,
    };
    use super::stop_windows::ConsoleStop;
    use crate::bridge_out::BridgeOut;
    use crate::config::{K4Settings, RunConfig};
    use crate::paths::{AppPaths, TrackerNamesFile, TrackerNamesLoadNotice};
    #[cfg(feature = "unverified-commands")]
    use openut_runtime::power::{PowerAction, PowerBlock, PowerConfig, PowerInput, PowerOutput};

    const IDLE_POLL: Duration = Duration::from_millis(100);
    const SEND_POLL_MS: u64 = 10;
    #[cfg(feature = "unverified-commands")]
    const SETUP_RECOVERY_WAIT_MS: u64 = 2_000;
    const CONSOLE_INTERVAL_US: u64 = 1_000_000;
    const LOG_INTERVAL_US: u64 = 10_000_000;
    const TRACKER_NAMES_SAVE_NOTICE: &str = "トラッカーの名前の表を保存できませんでした。この起動では、新しいトラッカーには届いた順の名前を使います。";

    #[cfg(feature = "unverified-commands")]
    #[derive(Default)]
    struct TrialUi {
        pairing: Option<PairingRuntime>,
        setup: Option<SetupUiRuntime>,
        power: Option<PowerUiRuntime>,
    }

    struct RunSettings {
        config: RunConfig,
        frequency: FrequencySettings,
    }

    pub fn start(options: super::RunOptions) -> Result<(), String> {
        if options.trial == Some(Trial::K5) {
            return Err("ペアリングの試験はメインウィンドウから操作してください。".to_owned());
        }
        start_internal(
            options,
            #[cfg(feature = "unverified-commands")]
            TrialUi::default(),
        )
    }

    #[cfg(feature = "unverified-commands")]
    pub(super) fn start_pairing(
        options: super::RunOptions,
        runtime: PairingRuntime,
    ) -> Result<(), String> {
        start_internal(
            options,
            TrialUi {
                pairing: Some(runtime),
                ..TrialUi::default()
            },
        )
    }

    #[cfg(feature = "unverified-commands")]
    pub(super) fn start_setup_ui(
        options: super::RunOptions,
        runtime: SetupUiRuntime,
    ) -> Result<(), String> {
        start_internal(
            options,
            TrialUi {
                setup: Some(runtime),
                ..TrialUi::default()
            },
        )
    }

    #[cfg(feature = "unverified-commands")]
    pub(super) fn start_power(
        options: super::RunOptions,
        runtime: PowerUiRuntime,
    ) -> Result<(), String> {
        start_internal(
            options,
            TrialUi {
                power: Some(runtime),
                ..TrialUi::default()
            },
        )
    }

    fn start_internal(
        options: super::RunOptions,
        #[cfg(feature = "unverified-commands")] ui: TrialUi,
    ) -> Result<(), String> {
        let paths = AppPaths::resolve(options.config_path.as_deref(), None);
        #[cfg(feature = "unverified-commands")]
        let frequency = ui
            .pairing
            .as_ref()
            .map(PairingRuntime::frequency)
            .or_else(|| ui.setup.as_ref().map(SetupUiRuntime::frequency))
            .or_else(|| ui.power.as_ref().map(PowerUiRuntime::frequency));
        #[cfg(not(feature = "unverified-commands"))]
        let frequency: Option<FrequencySettings> = None;
        let frequency =
            frequency.unwrap_or_else(|| FrequencySettings::open(paths.config.as_deref()));
        let mut log = AppLog::open();
        #[cfg(feature = "unverified-commands")]
        {
            let marker = openut_command::TRIAL_BUILD_MARKER;
            println!("{marker}　試し用の版");
            log.write(format_args!("{marker}　試し用の版"));
            if let Some(trial) = options.trial {
                for line in trial.scope().startup_lines() {
                    println!("{line}");
                    log.write(format_args!("{line}"));
                }
            }
        }
        log.write(format_args!("OpenUT を起動します。"));
        let (config, warning) = RunConfig::read(paths.config.as_deref());
        if let Some(warning) = warning {
            if warning == crate::config::ConfigWarning::BridgeMotion {
                report_notice(warning.message(), &mut io::stdout().lock(), &mut log)?;
            } else {
                log.write(format_args!("{}", warning.message()));
            }
        }
        if let Some(notice) = crate::driver_reg::hub_driver()
            .ok()
            .and_then(|driver| driver.startup_notice())
        {
            report_notice(notice, &mut io::stdout().lock(), &mut log)?;
        }
        let result = run_with(
            RunSettings { config, frequency },
            options.trial,
            options.record,
            TrackerNamesFile::new(paths.tracker_names),
            &mut log,
            #[cfg(feature = "unverified-commands")]
            ui,
        );
        match &result {
            Ok(()) => log.write(format_args!("OpenUT を終了しました。")),
            Err(reason) => log.write(format_args!("OpenUT を停止しました。{reason}")),
        }
        result
    }

    fn run_with(
        settings: RunSettings,
        trial_mode: Option<Trial>,
        record: bool,
        mut names_file: TrackerNamesFile,
        log: &mut AppLog,
        #[cfg(feature = "unverified-commands")] ui: TrialUi,
    ) -> Result<(), String> {
        #[cfg(feature = "unverified-commands")]
        let TrialUi {
            mut pairing,
            setup: setup_ui,
            power: power_ui,
        } = ui;
        let RunSettings { config, frequency } = settings;
        let guard = ServerGuard::default();
        let mut processes =
            ProcessList::new().map_err(|_| "VIVE Hub の動作を確認できませんでした。".to_owned())?;
        let initially_running = processes.server_running(&guard);
        let console_stop = create_console_stop()?;
        #[cfg(feature = "unverified-commands")]
        let (initially_running, setup_source, recovered_start) = if let Some(ui) = &setup_ui {
            let probe = |hub_running, log: &mut AppLog| {
                probe_source(hub_running, || {
                    DeviceList::new()
                        .and_then(|devices| devices.open_dongle().map(|source| (devices, source)))
                        .inspect_err(|error| log.write(format_args!("{error}")))
                        .ok()
                })
            };
            let (source, recovered_start) = match probe(initially_running, log) {
                Ok(source) => (source, false),
                Err(block) => {
                    let Some(source) =
                        wait_for_setup_source(ui, config.setup, block, &console_stop, || {
                            probe(processes.server_running(&guard), log)
                        })
                    else {
                        return Ok(());
                    };
                    (source, true)
                }
            };
            (false, Some(source), recovered_start)
        } else {
            (initially_running, None, false)
        };
        if let Some(trial @ (Trial::K4 | Trial::K6)) = trial_mode
            && initially_running
        {
            return Err(hub_already_running(trial));
        }
        let mut runtime_clock = RuntimeClock(Instant::now());
        let mut hub = HubStatus::new(initially_running, Instant::now());
        let physical = trial_mode.is_some() && !initially_running;
        #[cfg(feature = "unverified-commands")]
        let operation_scope = trial_mode
            .map(|trial| trial.scope().operation_scope())
            .unwrap_or_default();
        let startup = match (trial_mode, physical) {
            (Some(Trial::K4), true) => {
                "VIVE Hub のサーバーが停止しています。K4 の試験送信を準備します。"
            }
            (Some(Trial::K5), true) => {
                "VIVE Hub のサーバーが停止しています。K5 の試験送信を準備します。"
            }
            (Some(Trial::K6), true) => {
                "VIVE Hub のサーバーが停止しています。K6 の試験送信を準備します。"
            }
            (Some(Trial::W14), true) => {
                "VIVE Hub のサーバーが停止しています。W14 の試験送信を準備します。"
            }
            _ => hub.message(),
        };
        report_notice(startup, &mut io::stdout().lock(), log)?;
        #[cfg(feature = "unverified-commands")]
        let mut setup = (trial_mode == Some(Trial::K6))
            .then(|| SetupRuntime::open(config.setup))
            .transpose()
            .map_err(|_| "K6 の試験には入力できるコンソールが必要です。".to_owned())?;
        #[cfg(feature = "unverified-commands")]
        if let Some((setup, ui)) = setup.as_mut().zip(setup_ui.as_ref()) {
            setup.attach_ui(ui);
        }
        let (names, name_load_notice) = names_file.load();
        if let Some(notice) = name_load_notice {
            if notice == TrackerNamesLoadNotice::Busy {
                return Err(notice.message().to_owned());
            }
            report_notice(notice.message(), &mut io::stdout().lock(), log)?;
        }
        let mut bridge = BridgeOut::bind(config.port)
            .map_err(|error| format!("SteamVR への送信を準備できません（{}）。", error.kind()))?;
        #[cfg(feature = "unverified-commands")]
        let stop = setup_ui
            .as_ref()
            .map(SetupUiRuntime::stop_flag)
            .or_else(|| power_ui.as_ref().map(PowerUiRuntime::stop_flag));
        #[cfg(not(feature = "unverified-commands"))]
        let stop: Option<Arc<AtomicBool>> = None;
        let stop = stop.unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
        let pairing_trial = trial_mode == Some(Trial::K5);
        if pairing_trial {
            println!("終了するには、トレイの「終了」を選ぶか、Ctrl+C を押してください。");
        } else if matches!(trial_mode, Some(Trial::K6 | Trial::W14)) {
            println!("終了するには、Ctrl+C を押してください。");
        } else {
            install_console_stop(&stop)?;
        }
        if stop_requested(&stop, &console_stop) {
            return Ok(());
        }
        let mut tracking = make_tracker(config.k4, physical);
        #[cfg(feature = "unverified-commands")]
        let mut power =
            (trial_mode == Some(Trial::W14)).then(|| PowerRuntime::new(PowerConfig::default()));
        #[cfg(feature = "unverified-commands")]
        if pairing.is_some() {
            tracking.enable_pairing();
        }
        #[cfg(not(feature = "unverified-commands"))]
        let setup_source: Option<(DeviceList, _)> = None;
        let (devices, source) = match setup_source {
            Some((devices, source)) => (devices, Ok(source)),
            None => {
                let devices = DeviceList::new().map_err(|error| error.to_string())?;
                let source = devices.open_dongle();
                (devices, source)
            }
        };
        let source = match source {
            Ok(source) => source,
            Err(error) => {
                #[cfg(feature = "unverified-commands")]
                if let Some(pairing) = pairing.as_mut() {
                    log.write(format_args!("{error}"));
                    return wait_for_pairing_exit(
                        pairing,
                        &mut tracking,
                        || {
                            pairing_block(missing_dongle_reason(
                                None,
                                processes.server_running(&guard),
                            ))
                        },
                        runtime_clock,
                        &stop,
                        &console_stop,
                    );
                }
                #[cfg(feature = "unverified-commands")]
                if let Some((ui, power)) = power_ui.as_ref().zip(power.as_mut()) {
                    log.write(format_args!("{error}"));
                    return wait_for_power_exit(
                        ui,
                        power,
                        TrackingDisplay::new(),
                        || {
                            power_block(missing_dongle_reason(
                                None,
                                processes.server_running(&guard),
                            ))
                        },
                        runtime_clock,
                        &console_stop,
                        log,
                    );
                }
                return Err(error.to_string());
            }
        };
        let camera_rate = frequency.snapshot().rate;
        log.write(format_args!(
            "{}",
            super::effective_settings_line(config.bridge, trial_mode, camera_rate)
        ));
        let mut transport = open_transport(
            config.k4,
            camera_rate,
            physical,
            trial_mode.unwrap_or(Trial::K4).scope(),
            &devices,
            tracking.current(),
        )?
        .with_frequency(frequency);
        #[cfg(feature = "unverified-commands")]
        let safety = physical.then(|| Arc::new(SendSafety::new(transport.safety_gate())));
        #[cfg(feature = "unverified-commands")]
        let _monitor = safety
            .as_ref()
            .zip(trial_mode)
            .map(|(safety, mode)| {
                HubMonitor::start(
                    Arc::clone(safety),
                    runtime_clock,
                    config.k4.hub_check_ms,
                    mode,
                )
            })
            .transpose()?;
        #[cfg(feature = "unverified-commands")]
        let source = PairingSource::new(
            source,
            safety
                .as_ref()
                .filter(|_| pairing.is_some() || setup_ui.is_some() || power_ui.is_some())
                .cloned(),
            move || runtime_clock.mono_us() / 1_000,
        );
        let mut recording = if record {
            let local = env::var_os("LOCALAPPDATA")
                .ok_or_else(|| "記録の保存先が見つかりません。".to_owned())?;
            let dongle = devices.dongle().map_err(|error| error.to_string())?;
            let recording = Recording::open(
                &PathBuf::from(local),
                runtime_clock.now(),
                dongle,
                initially_running,
            )
            .map_err(recording_error)?;
            report_notice(
                &format!(
                    "記録を開始しました。保存先は {} です。",
                    recording.destination()
                ),
                &mut io::stdout().lock(),
                log,
            )?;
            Some(recording)
        } else {
            None
        };
        let record_deadline = recording.as_ref().map(Recording::deadline_us);
        let recorded_dropped = AtomicU64::new(0);
        let on_overflow = |stamp: Stamp| {
            #[cfg(feature = "unverified-commands")]
            if let Some(safety) = &safety {
                safety.trip(stamp.mono_us / 1_000, SafetyReason::CaptureOverflow);
            }
            if record_deadline.is_some_and(|deadline| stamp.mono_us < deadline) {
                recorded_dropped.fetch_add(1, Ordering::Relaxed);
            }
        };

        // Prepare the output consumer before the reader can fill its bounded
        // queue. SteamVR and dashboard startup can take longer than that queue.
        let mut progress = Progress::new();
        let mut console = io::stdout().lock();
        let mut events = tracking.start(0);
        #[cfg(feature = "unverified-commands")]
        if power.is_some() {
            for notice in progress.display.apply(0, events.iter().cloned()) {
                writeln!(console, "{notice}").map_err(console_error)?;
            }
            events.retain(|output| !matches!(output, openut_runtime::Output::Event(_)));
        }
        let calibration_origin = runtime_clock.0;
        let startup_log = &mut *log;
        let result = capture_prepared(
            source,
            runtime_clock,
            &stop,
            on_overflow,
            || {
                let mut pipeline =
                    Pipeline::new(session_id(), 0, config.axis_map, config.body_rotation)
                        .with_prediction(
                            config.bridge.send_velocity,
                            config.bridge.extra_prediction_ms,
                        )
                        .with_angular_velocity(config.bridge.angular_velocity)
                        .with_tracker_names(names, move |bytes| names_file.save(bytes));
                let calibration =
                    CalibrationRuntime::start(calibration_origin, config, startup_log);
                calibration.apply_to(&mut pipeline);
                Ok((pipeline, calibration, startup_log))
            },
            |(mut pipeline, mut calibration, log), stream, dropped| {
                let mut resume_shadow = false;
                let mut pending_capture = None;
                #[cfg(feature = "unverified-commands")]
                let mut observed_stop = false;
                // A fresh read handle needs time to receive tracker reports after a startup retry.
                #[cfg(feature = "unverified-commands")]
                let mut recovery_deadline = recovered_start.then(|| {
                    (runtime_clock.mono_us() / 1_000).saturating_add(SETUP_RECOVERY_WAIT_MS)
                });
                let interrupted =
                    || stop.load(Ordering::Relaxed) || (!pairing_trial && console_stop.requested());
                let run: Result<(), String> = (|| loop {
                    if interrupted() {
                        break Ok(());
                    }
                    if !transport.active()
                        && let Some(message) =
                            hub.poll(Instant::now(), || processes.server_running(&guard))
                    {
                        report_notice(message, &mut console, log)?;
                    }
                    #[cfg(feature = "unverified-commands")]
                    let calibration_allowed = !calibration.has_pending_setup_invalidation()
                        && !setup.as_ref().is_some_and(SetupRuntime::blocks_calibration);
                    #[cfg(not(feature = "unverified-commands"))]
                    let calibration_allowed = true;
                    let button_start_allowed = calibration_allowed && !hub.running();
                    #[cfg(feature = "unverified-commands")]
                    let button_start_allowed = button_start_allowed
                        && !setup
                            .as_ref()
                            .is_some_and(|setup| setup.flow().view().identify_blinking)
                        && !safety
                            .as_ref()
                            .and_then(|state| state.notice())
                            .is_some_and(|notice| notice.reason == SafetyReason::HubAppeared);
                    calibration.set_button_start_allowed(button_start_allowed, log);
                    if calibration_allowed {
                        calibration
                            .poll(&mut pipeline, &mut console, log)
                            .map_err(console_error)?;
                    }
                    let timeout =
                        if transport.active() || transport.needs_tick() || !events.is_empty() {
                            Duration::from_millis(SEND_POLL_MS)
                        } else {
                            IDLE_POLL
                        };
                    pending_capture = match stream.recv_timeout(timeout) {
                        Ok(item) => Some(item),
                        Err(RecvTimeoutError::Timeout) => None,
                        Err(RecvTimeoutError::Disconnected) => break Ok(()),
                    };
                    if interrupted() {
                        break Ok(());
                    }
                    #[cfg(feature = "unverified-commands")]
                    let mut setup_observation = None;
                    match &pending_capture {
                        Some(CaptureItem::Report(report)) => {
                            #[cfg(feature = "unverified-commands")]
                            if setup.is_some() {
                                let (outputs, observation) = tracking.report_with_setup(report);
                                events.extend(outputs);
                                setup_observation = observation;
                            } else {
                                events.extend(tracking.report(report));
                            }
                            #[cfg(not(feature = "unverified-commands"))]
                            events.extend(tracking.report(report));
                        }
                        Some(CaptureItem::Idle(at)) => {
                            events.extend(tracking.advance_to(at.mono_us / 1_000))
                        }
                        None => {}
                    }
                    if interrupted() {
                        break Ok(());
                    }
                    #[cfg(feature = "unverified-commands")]
                    if let Some(power) = power.as_mut() {
                        let input_ms = match &pending_capture {
                            Some(CaptureItem::Report(report)) => report.mono_us / 1_000,
                            Some(CaptureItem::Idle(at)) => at.mono_us / 1_000,
                            None => runtime_clock.mono_us() / 1_000,
                        };
                        let input_ms = power.effective_at(input_ms);
                        // The cut reaches the engine before its matching power mark, with exactly
                        // the same timestamp even when a worker receipt is processed later.
                        for notice in progress.display.apply(input_ms, events.iter().cloned()) {
                            writeln!(console, "{notice}").map_err(console_error)?;
                        }
                        events.retain(|output| !matches!(output, openut_runtime::Output::Event(_)));
                        power.update_connections(input_ms, &tracking);
                    }
                    // Publish tracker changes before writing files or processing bridge packets.
                    let now = runtime_clock.now();
                    let now_ms = now.mono_us / 1_000;
                    let was_active = transport.active();
                    let unix_s = u64::try_from(now.wall_ms).unwrap_or(0) / 1_000;
                    #[cfg(feature = "unverified-commands")]
                    if let Some(pairing) = pairing.as_mut() {
                        let allowed = pairing_allowed(
                            safety.as_ref().and_then(|state| state.notice()),
                            hub.running(),
                            transport.active(),
                        );
                        events.extend(tracking.set_pairing_allowed(now_ms, allowed));
                        match pairing.tick(
                            now_ms,
                            &tracking.pairing_view(),
                            console_stop.requested(),
                        ) {
                            Tick::Actions(actions) => {
                                let hub_running = hub.running()
                                    || !actions.is_empty() && processes.server_running(&guard);
                                if !actions.is_empty() {
                                    if hub_running
                                        && let Some(safety) = &safety
                                        && safety.notice().is_none()
                                    {
                                        safety.trip(now_ms, SafetyReason::HubAppeared);
                                    }
                                    events.extend(tracking.set_pairing_allowed(
                                        now_ms,
                                        pairing_allowed(
                                            safety.as_ref().and_then(|state| state.notice()),
                                            hub_running,
                                            transport.active(),
                                        ),
                                    ));
                                }
                                for action in actions {
                                    let operation = match &action {
                                        PairingAction::Open => Some(Operation::Pair),
                                        PairingAction::Unpair { slot, .. } => {
                                            Some(Operation::Unpair(*slot))
                                        }
                                        // Closing an accepted window is its continuation.
                                        PairingAction::Close => None,
                                    };
                                    let decision = operation.map_or(Decision::Allow, |operation| {
                                        operation_state(&tracking, setup.as_ref(), power.as_ref())
                                            .decide(
                                                operation,
                                                operation_gate(
                                                    operation_scope,
                                                    safety
                                                        .as_ref()
                                                        .and_then(|state| state.notice()),
                                                    hub_running,
                                                    true,
                                                    false,
                                                    tracking.has_attached(),
                                                ),
                                            )
                                    });
                                    let allowed = match decision {
                                        Decision::Allow => Ok(()),
                                        Decision::Ignore => continue,
                                        Decision::Block(reason) => Err(pairing_block(reason)),
                                    };
                                    events.extend(tracking.pairing_action(now_ms, action, allowed));
                                }
                            }
                            Tick::Stop => break Ok(()),
                            Tick::CloseUnconfirmed => {
                                break Err(
                                    "ペアリングの受け付けを終了できたか確認できませんでした。"
                                        .to_owned(),
                                );
                            }
                        }
                    }
                    #[cfg(feature = "unverified-commands")]
                    if let Some(power) = power.as_mut() {
                        // Check the Hub immediately before accepting a user action as well as in
                        // the independent monitor. The physical gate performs its own final check.
                        let mut action = power_ui.as_ref().and_then(PowerUiRuntime::next_action);
                        let hub_running =
                            hub.running() || action.is_some() && processes.server_running(&guard);
                        if hub_running
                            && let Some(safety) = &safety
                            && safety.notice().is_none()
                        {
                            safety.trip(now_ms, SafetyReason::HubAppeared);
                        }
                        let notice = safety.as_ref().and_then(|safety| safety.notice());
                        power.set_allowed(
                            now_ms,
                            power_allowed(notice, hub_running, transport.active()),
                        );
                        while let Some(next) = action {
                            let operations =
                                operation_state(&tracking, setup.as_ref(), Some(power));
                            let gate = operation_gate(
                                operation_scope,
                                notice,
                                hub_running,
                                true,
                                false,
                                tracking.has_attached(),
                            );
                            power.action_checked(now_ms, next, operations, gate);
                            action = power_ui.as_ref().and_then(PowerUiRuntime::next_action);
                        }
                        power.apply(now_ms, PowerInput::Tick);
                    }
                    #[cfg(feature = "unverified-commands")]
                    let outputs = if let Some(setup) = setup.as_mut() {
                        use openut_runtime::setup::{SetupGate, SetupInput};

                        let notice = safety.as_ref().and_then(|safety| safety.notice());
                        let gate = SetupGate {
                            trial_enabled: was_active && notice.is_none(),
                            dongle_present: !notice
                                .is_some_and(|notice| notice.reason == SafetyReason::DongleRemoved),
                            hub_running: notice
                                .is_some_and(|notice| notice.reason == SafetyReason::HubAppeared),
                        };
                        setup.set_gate(now_ms, gate);
                        setup.update_connections(now_ms, &tracking);
                        let action = setup_ui.as_ref().and_then(SetupUiRuntime::next_action);
                        if action == Some(SetupAction::Cancel) {
                            recovery_deadline = None;
                            setup.apply(now_ms, SetupInput::Cancel);
                        }
                        if let Some(input) = setup_observation {
                            setup.apply(now_ms, input);
                        }
                        let start = action == Some(SetupAction::Start)
                            || recovery_deadline.is_some_and(|deadline| {
                                !waiting_for_tracker(now_ms, deadline, setup.flow().start_block())
                            });
                        if start && let Some(ui) = &setup_ui {
                            recovery_deadline = None;
                            let hub_running = hub.running() || processes.server_running(&guard);
                            if let Some(safety) = &safety
                                && notice.is_none()
                                && hub_running
                            {
                                safety.trip(now_ms, SafetyReason::HubAppeared);
                                setup.set_gate(
                                    now_ms,
                                    SetupGate {
                                        trial_enabled: false,
                                        hub_running: true,
                                        ..gate
                                    },
                                );
                            }
                            let operations =
                                operation_state(&tracking, Some(setup), power.as_ref());
                            let gate = operation_gate(
                                operation_scope,
                                safety.as_ref().and_then(|state| state.notice()),
                                hub_running,
                                true,
                                setup.flow().has_trackers(),
                                tracking.has_attached(),
                            );
                            ui.reply_to_start(setup.start_checked(now_ms, operations, gate));
                        }
                        let operations = operation_state(&tracking, Some(setup), power.as_ref());
                        let has_trackers = setup.flow().has_trackers();
                        if let Some(host) = setup.poll_control_checked(now_ms, operations, || {
                            let hub_running = hub.running() || processes.server_running(&guard);
                            if hub_running
                                && let Some(safety) = &safety
                                && safety.notice().is_none()
                            {
                                safety.trip(now_ms, SafetyReason::HubAppeared);
                            }
                            operation_gate(
                                operation_scope,
                                safety.as_ref().and_then(|state| state.notice()),
                                hub_running,
                                true,
                                has_trackers,
                                tracking.has_attached(),
                            )
                        }) {
                            match setup.prepare_selected_host(now_ms, || {
                                calibration.prepare_setup_invalidation()
                            }) {
                                Ok(()) => {
                                    events.extend(tracking.setup_prepare_host(now_ms, host));
                                    setup.update_connections(now_ms, &tracking);
                                }
                                Err(error) => {
                                    report_notice(
                                        &format!(
                                            "キャリブレーションの無効化を保存できないため、セットアップを中止しました（{}）。",
                                            error.kind()
                                        ),
                                        &mut console,
                                        log,
                                    )?;
                                }
                            }
                        }
                        setup.apply(now_ms, SetupInput::Tick);
                        events.extend(setup.reconcile_host(now_ms, &mut tracking));

                        apply_setup_effects(
                            setup,
                            now_ms,
                            config,
                            &mut calibration,
                            &mut pipeline,
                            &mut progress.display,
                            log,
                        );
                        if stop_requested(&stop, &console_stop) {
                            break Ok(());
                        }
                        let outputs = transport.step_with_setup(
                            now_ms,
                            unix_s,
                            &mut tracking,
                            std::mem::take(&mut events),
                            setup,
                        );
                        events.extend(setup.reconcile_host(now_ms, &mut tracking));
                        apply_setup_effects(
                            setup,
                            now_ms,
                            config,
                            &mut calibration,
                            &mut pipeline,
                            &mut progress.display,
                            log,
                        );
                        outputs
                    } else if let Some(power) = power.as_mut() {
                        transport.step_with_power(
                            now_ms,
                            unix_s,
                            &mut tracking,
                            std::mem::take(&mut events),
                            power,
                        )
                    } else {
                        transport.step(now_ms, unix_s, &mut tracking, std::mem::take(&mut events))
                    };
                    #[cfg(not(feature = "unverified-commands"))]
                    let outputs =
                        transport.step(now_ms, unix_s, &mut tracking, std::mem::take(&mut events));
                    let stop_message = (was_active && !transport.active())
                        .then_some("K4 の送り口を停止しました。読み取りを続けます。");
                    #[cfg(feature = "unverified-commands")]
                    let stop_message = if !observed_stop
                        && let Some(notice) = safety.as_ref().and_then(|state| state.notice())
                    {
                        // Keep the device transport until its exact stop is recorded.
                        observed_stop = true;
                        if let Some(setup) = setup.as_mut() {
                            transport.stop_after_notice_with_setup(
                                now_ms,
                                &mut tracking,
                                notice,
                                setup,
                            );
                            apply_setup_effects(
                                setup,
                                now_ms,
                                config,
                                &mut calibration,
                                &mut pipeline,
                                &mut progress.display,
                                log,
                            );
                        } else if let Some(power) = power.as_mut() {
                            transport.stop_after_notice_with_power(
                                now_ms,
                                &mut tracking,
                                notice,
                                power,
                            );
                        } else {
                            transport.stop_after_notice(now_ms, &mut tracking, notice);
                        }
                        if notice.reason == SafetyReason::HubAppeared {
                            hub = HubStatus::new(true, Instant::now());
                        }
                        Some(safety_stop_message(notice.reason))
                    } else {
                        stop_message
                    };
                    log_transport(&mut transport, log);
                    #[cfg(feature = "unverified-commands")]
                    if let Some(power) = power.as_mut() {
                        apply_power_effects(power, &mut progress.display, power_ui.as_ref(), log);
                    }
                    if let Some(message) = stop_message {
                        resume_shadow = true;
                        report_notice(message, &mut console, log)?;
                    }
                    if resume_shadow && !transport.needs_tick() {
                        transport = K4Transport::shadow(
                            config.k4.send_gap_ms,
                            tracking.current(),
                            trial_mode.unwrap_or(Trial::K4).scope(),
                        );
                        resume_shadow = false;
                    }
                    let item = pending_capture.take();
                    if let Some(item) = &item {
                        record_item(
                            &mut recording,
                            item,
                            recorded_dropped.load(Ordering::Relaxed),
                            &mut console,
                            log,
                        )?;
                    }
                    let (at, packets) = match item {
                        Some(CaptureItem::Report(report)) => {
                            let (packets, sample) =
                                pipeline.report_with_sample(&report, runtime_clock.mono_us());
                            if let Some(button) = pipeline.take_tracker_button() {
                                calibration.add_button(button.tracker, button.at, button.pressed);
                            }
                            if let Some((tracker, sample)) = sample {
                                calibration.add_tracker(tracker, sample);
                            }
                            (report.mono_us, packets)
                        }
                        Some(CaptureItem::Idle(at)) => {
                            (at.mono_us, pipeline.advance_to(at.mono_us))
                        }
                        None => (runtime_clock.mono_us(), Vec::new()),
                    };
                    if pipeline.take_tracker_name_save_notice() {
                        report_notice(TRACKER_NAMES_SAVE_NOTICE, &mut console, log)?;
                    }
                    if pipeline.take_routing_capacity_notice() {
                        report_notice(
                            &format!(
                                "SteamVR に渡せるトラッカーの数（{MAX_DEVICES}）を超えました。OpenUT と SteamVR を起動し直してください。"
                            ),
                            &mut console,
                            log,
                        )?;
                    }
                    for mut packet in packets {
                        if interrupted() {
                            break;
                        }
                        match &mut packet.payload {
                            Payload::DeviceList(devices) => progress.announce_devices(devices, log),
                            Payload::Pose(pose) => {
                                pipeline.update_pose_age(pose, at, runtime_clock.mono_us());
                            }
                        }
                        if !interrupted() {
                            bridge.send(&packet);
                        }
                    }
                    if interrupted() {
                        break Ok(());
                    }
                    #[cfg(feature = "unverified-commands")]
                    if let Some(setup) = setup.as_mut() {
                        setup.print(now_ms, &mut console).map_err(console_error)?;
                    }
                    for notice in progress.display.apply(now_ms, outputs) {
                        writeln!(console, "{notice}").map_err(console_error)?;
                    }
                    #[cfg(feature = "unverified-commands")]
                    let setup_flow = setup.as_ref().map(SetupRuntime::flow);
                    #[cfg(not(feature = "unverified-commands"))]
                    let setup_flow = None;
                    progress.display.update_map_and_calibration(
                        tracking.host_map(),
                        calibration.usable_for_current_space(),
                        setup_flow,
                    );
                    #[cfg(feature = "unverified-commands")]
                    if let Some(pairing) = pairing.as_mut() {
                        publish_display(pairing, progress.display.model(), tracking.pairing_view());
                    }
                    #[cfg(feature = "unverified-commands")]
                    if let Some((ui, setup)) = setup_ui.as_ref().zip(setup.as_ref()) {
                        publish_setup(
                            ui,
                            setup,
                            &progress.display,
                            config.setup,
                            setup_restart_required(
                                safety.as_ref().and_then(|state| state.notice()),
                                hub.running(),
                                transport.active(),
                            ),
                        );
                    }
                    #[cfg(feature = "unverified-commands")]
                    if let Some((ui, power)) = power_ui.as_ref().zip(power.as_ref()) {
                        publish_power(ui, power, &progress.display);
                    }
                    progress
                        .update(
                            at,
                            &pipeline,
                            &bridge,
                            dropped.load(Ordering::Relaxed),
                            &mut console,
                            log,
                        )
                        .map_err(console_error)?;
                })();
                let stopped_at = runtime_clock.mono_us() / 1_000;
                #[cfg(feature = "unverified-commands")]
                if let Some(setup) = setup.as_mut() {
                    use openut_runtime::setup::{SetupGate, SetupInput, Stage, StartSent};

                    setup.set_gate(stopped_at, SetupGate::default());
                    transport.stop_with_setup(stopped_at, &mut tracking, setup);
                    let _ =
                        transport.step_with_setup(stopped_at, 0, &mut tracking, Vec::new(), setup);
                    let dongle_removed = safety
                        .as_ref()
                        .and_then(|state| state.notice())
                        .is_some_and(|notice| notice.reason == SafetyReason::DongleRemoved);
                    if setup.flow().view().start_sent == StartSent::Pending {
                        // A send whose worker result is still outstanding can have reached the device.
                        setup.apply(
                            stopped_at.saturating_add(config.setup.start_wait_ms),
                            SetupInput::Tick,
                        );
                    }
                    if dongle_removed && setup.flow().view().stage == Stage::Saving {
                        // Further save evidence cannot arrive on the lost connection.
                        setup.apply(
                            stopped_at.saturating_add(config.setup.save_wait_ms),
                            SetupInput::Tick,
                        );
                    }
                    apply_setup_effects(
                        setup,
                        stopped_at,
                        config,
                        &mut calibration,
                        &mut pipeline,
                        &mut progress.display,
                        log,
                    );
                    if let Some(ui) = &setup_ui
                        && dongle_removed
                    {
                        note_dongle_removed(&mut progress.display, stopped_at);
                        progress.display.update_map_and_calibration(
                            tracking.host_map(),
                            calibration.usable_for_current_space(),
                            Some(setup.flow()),
                        );
                        publish_setup(
                            ui,
                            setup,
                            &progress.display,
                            config.setup,
                            setup_restart_required(
                                safety.as_ref().and_then(|state| state.notice()),
                                hub.running(),
                                transport.active(),
                            ),
                        );
                    }
                } else if let Some(power) = power.as_mut() {
                    let reason =
                        safety
                            .as_ref()
                            .and_then(|state| state.notice())
                            .and_then(|notice| {
                                power_allowed(
                                    Some(notice),
                                    hub.running() || processes.server_running(&guard),
                                    false,
                                )
                                .err()
                            });
                    power.stop(stopped_at, reason);
                    transport.stop_with_power(stopped_at, &mut tracking, power);
                    apply_power_effects(power, &mut progress.display, power_ui.as_ref(), log);
                } else {
                    transport.stop(stopped_at, &mut tracking);
                }
                #[cfg(not(feature = "unverified-commands"))]
                transport.stop(stopped_at, &mut tracking);
                stop.store(true, Ordering::Relaxed);
                #[cfg(feature = "unverified-commands")]
                if !observed_stop
                    && let Some(notice) = safety.as_ref().and_then(|state| state.notice())
                {
                    transport.record_stop_notice(notice);
                }
                log_transport(&mut transport, log);
                let result = run.and_then(|()| {
                    if recording.is_some() {
                        drain_after_stop(&stop, &stream, pending_capture, |item| {
                            record_item(
                                &mut recording,
                                item,
                                recorded_dropped.load(Ordering::Relaxed),
                                &mut console,
                                log,
                            )
                        })?;
                    }
                    Ok(())
                });
                calibration.finish(log);
                result
            },
        );
        if let Some(writer) = &mut recording {
            writer.set_dropped_reports(recorded_dropped.load(Ordering::Relaxed));
        }
        let reason = if result.is_ok() {
            EndReason::Complete
        } else {
            EndReason::ReadError
        };
        let finish = close_recording(
            recording,
            runtime_clock.now(),
            reason,
            &mut io::stdout().lock(),
            log,
        );
        #[cfg(feature = "unverified-commands")]
        if let Some((ui, power)) = power_ui.as_ref().zip(power.as_mut())
            && safety
                .as_ref()
                .and_then(|state| state.notice())
                .is_some_and(|notice| notice.reason == SafetyReason::DongleRemoved)
            && !console_stop.requested()
        {
            finish?;
            if let Err(error) = result {
                log.write(format_args!("{error}"));
            }
            return wait_for_power_exit(
                ui,
                power,
                TrackingDisplay::new(),
                || {
                    power_block(missing_dongle_reason(
                        safety.as_ref().and_then(|state| state.notice()),
                        processes.server_running(&guard),
                    ))
                },
                runtime_clock,
                &console_stop,
                log,
            );
        }
        #[cfg(feature = "unverified-commands")]
        if let Some(ui) = &setup_ui
            && safety
                .as_ref()
                .and_then(|state| state.notice())
                .is_some_and(|notice| notice.reason == SafetyReason::DongleRemoved)
        {
            finish?;
            if let Err(error) = result {
                log.write(format_args!("{error}"));
            }
            wait_for_setup_quit(
                ui,
                || {
                    setup_block(missing_dongle_reason(
                        safety.as_ref().and_then(|state| state.notice()),
                        processes.server_running(&guard),
                    ))
                },
                &console_stop,
            );
            return Ok(());
        }
        #[cfg(feature = "unverified-commands")]
        if let Some(pairing) = pairing.as_mut()
            && safety
                .as_ref()
                .and_then(|state| state.notice())
                .is_some_and(|notice| notice.reason == SafetyReason::DongleRemoved)
            && !console_stop.requested()
        {
            finish?;
            if let Err(error) = result {
                log.write(format_args!("{error}"));
            }
            stop.store(false, Ordering::Relaxed);
            return wait_for_pairing_exit(
                pairing,
                &mut tracking,
                || {
                    pairing_block(missing_dongle_reason(
                        safety.as_ref().and_then(|state| state.notice()),
                        processes.server_running(&guard),
                    ))
                },
                runtime_clock,
                &stop,
                &console_stop,
            );
        }
        result.and(finish)
    }

    #[cfg(feature = "unverified-commands")]
    fn publish_setup(
        ui: &SetupUiRuntime,
        setup: &SetupRuntime,
        tracking: &TrackingDisplay,
        config: openut_runtime::setup::SetupConfig,
        restart_required: Option<Failure>,
    ) {
        let display = tracking.model();
        let host = setup
            .host_slot()
            .and_then(|slot| tracking.device_in_slot(&display, slot));
        ui.publish(SetupSnapshot {
            display,
            view: setup.flow().view(),
            restart_required,
            host,
            reach_tol_deg: config.scan.reach_tol_deg(),
        });
    }

    #[cfg(feature = "unverified-commands")]
    fn note_dongle_removed(display: &mut TrackingDisplay, at_ms: u64) {
        display.apply(
            at_ms,
            [openut_runtime::Output::Event(
                openut_core::event::Event::DongleRemoved,
            )],
        );
    }

    #[cfg(feature = "unverified-commands")]
    fn wait_for_setup_source(
        ui: &SetupUiRuntime,
        config: openut_runtime::setup::SetupConfig,
        mut failure: Failure,
        console_stop: &ConsoleStop,
        mut probe: impl FnMut() -> Result<(DeviceList, HidReportSource), Failure>,
    ) -> Option<(DeviceList, HidReportSource)> {
        let view = openut_runtime::setup::Setup::new(config).view();
        loop {
            let mut display = TrackingDisplay::new();
            if failure == Failure::DongleRemoved {
                note_dongle_removed(&mut display, 0);
            }
            ui.publish(SetupSnapshot {
                display: display.model(),
                view,
                restart_required: None,
                host: None,
                reach_tol_deg: config.scan.reach_tol_deg(),
            });
            while !ui.quit_requested() && !console_stop.requested() {
                if ui.next_action() == Some(SetupAction::Start) {
                    break;
                }
                thread::sleep(IDLE_POLL);
            }
            if ui.quit_requested() || console_stop.requested() {
                return None;
            }
            match probe() {
                Ok(source) => return Some(source),
                Err(block) => {
                    failure = block;
                    ui.reply_to_start(Err(SetupStartError::Blocked(block)));
                }
            }
        }
    }

    #[cfg(feature = "unverified-commands")]
    fn wait_for_setup_quit(
        ui: &SetupUiRuntime,
        mut blocking_reason: impl FnMut() -> Failure,
        console_stop: &ConsoleStop,
    ) {
        while !ui.quit_requested() && !console_stop.requested() {
            if ui.next_action() == Some(SetupAction::Start) {
                ui.reply_to_start(Err(SetupStartError::RestartRequired(blocking_reason())));
            }
            thread::sleep(IDLE_POLL);
        }
    }

    #[cfg(feature = "unverified-commands")]
    fn wait_for_pairing_exit(
        pairing: &mut PairingRuntime,
        tracking: &mut TrackerEvents,
        mut blocking_reason: impl FnMut() -> PairingBlock,
        mut clock: RuntimeClock,
        stop: &AtomicBool,
        console_stop: &ConsoleStop,
    ) -> Result<(), String> {
        let mut progress = TrackingDisplay::new();
        let mut started = tracking.start(clock.mono_us() / 1_000);
        started.push(openut_runtime::Output::Event(
            openut_core::event::Event::DongleRemoved,
        ));
        started
            .extend(tracking.set_pairing_allowed(clock.mono_us() / 1_000, Err(blocking_reason())));
        while !stop_requested(stop, console_stop) {
            let at_ms = clock.now().mono_us / 1_000;
            match pairing.tick(at_ms, &tracking.pairing_view(), false) {
                Tick::Actions(actions) => {
                    if !actions.is_empty() {
                        started.extend(tracking.set_pairing_allowed(at_ms, Err(blocking_reason())));
                    }
                    for action in actions {
                        started.extend(tracking.pairing_input(at_ms, PairingInput::Action(action)));
                    }
                }
                Tick::Stop => return Ok(()),
                Tick::CloseUnconfirmed => {
                    return Err(
                        "ペアリングの受け付けを終了できたか確認できませんでした。".to_owned()
                    );
                }
            }
            progress.apply(at_ms, std::mem::take(&mut started));
            publish_display(pairing, progress.model(), tracking.pairing_view());
            thread::sleep(IDLE_POLL);
        }
        Ok(())
    }

    #[cfg(feature = "unverified-commands")]
    fn apply_setup_effects(
        setup: &mut SetupRuntime,
        now_ms: u64,
        config: RunConfig,
        calibration: &mut CalibrationRuntime,
        pipeline: &mut Pipeline,
        display: &mut TrackingDisplay,
        log: &mut AppLog,
    ) {
        use openut_runtime::setup::{SetupOutput, StartSent};
        for effect in setup.take_effects() {
            match effect {
                SetupOutput::ClearCalibration => {
                    calibration.keep_setup_invalidation(config, pipeline, log)
                }
                SetupOutput::SuppressSync(on) => display.set_sync_suppressed(now_ms, on),
                SetupOutput::Send(_) | SetupOutput::ChangeHost(_) => {}
            }
        }
        if setup.flow().view().start_sent == StartSent::No {
            calibration.restore_unsent_setup(log);
        }
    }

    fn make_tracker(config: K4Settings, trial: bool) -> TrackerEvents {
        #[cfg(feature = "unverified-commands")]
        if trial {
            return TrackerEvents::trial_with_config(config.runtime);
        }
        let _ = trial;
        TrackerEvents::with_config(config.runtime)
    }

    fn open_transport(
        config: K4Settings,
        camera_rate: crate::hub_camera_rate::CameraRate,
        trial: bool,
        scope: super::TrialScope,
        devices: &DeviceList,
        current: openut_runtime::Current,
    ) -> Result<K4Transport, String> {
        #[cfg(feature = "unverified-commands")]
        if trial {
            use crate::dongle_send::{SendGate, spawn_windows_worker};
            use openut_command::CameraRate;

            let endpoint = devices.dongle_path().map_err(|error| error.to_string())?;
            let gate = Arc::new(SendGate::new(current));
            let worker = spawn_windows_worker(Arc::clone(&gate), endpoint.to_owned())
                .map_err(|_| "ドングルの送り口を開けませんでした。".to_owned())?;
            let rate = match camera_rate {
                crate::hub_camera_rate::CameraRate::Hz50 => CameraRate::Hz50,
                crate::hub_camera_rate::CameraRate::Hz60 => CameraRate::Hz60,
            };
            return Ok(K4Transport::with_worker(
                config.send_gap_ms,
                gate,
                worker,
                rate,
                config.wifi_country,
                scope,
            ));
        }
        let _ = (trial, devices, camera_rate);
        Ok(K4Transport::shadow(config.send_gap_ms, current, scope))
    }

    #[cfg(feature = "unverified-commands")]
    fn wait_for_power_exit(
        ui: &PowerUiRuntime,
        power: &mut PowerRuntime,
        mut display: TrackingDisplay,
        mut blocking_reason: impl FnMut() -> PowerBlock,
        clock: RuntimeClock,
        console_stop: &ConsoleStop,
        log: &mut AppLog,
    ) -> Result<(), String> {
        let at_ms = clock.mono_us() / 1_000;
        let reason = blocking_reason();
        if matches!(
            reason,
            PowerBlock::DongleMissing | PowerBlock::DongleStopped
        ) {
            note_dongle_removed(&mut display, at_ms);
        }
        power.set_allowed(at_ms, Err(reason));
        while !ui.quit_requested() && !console_stop.requested() {
            let at_ms = clock.mono_us() / 1_000;
            while let Some(action) = ui.next_action() {
                power.set_allowed(at_ms, Err(blocking_reason()));
                power.action(at_ms, action);
            }
            power.apply(at_ms, PowerInput::Tick);
            apply_power_effects(power, &mut display, Some(ui), log);
            publish_power(ui, power, &display);
            thread::sleep(IDLE_POLL);
        }
        Ok(())
    }

    #[cfg(feature = "unverified-commands")]
    fn apply_power_effects(
        power: &mut PowerRuntime,
        display: &mut TrackingDisplay,
        ui: Option<&PowerUiRuntime>,
        log: &mut AppLog,
    ) {
        for output in power.take_effects() {
            match output {
                PowerOutput::UserPowerOff(mark) => display.apply_power_mark(mark),
                PowerOutput::Blocked(reason) => {
                    if let Some(ui) = ui {
                        ui.blocked(reason);
                    }
                }
                PowerOutput::Log(line) => log.write(format_args!("{line}")),
                PowerOutput::Send(_) => unreachable!("power adapter stores sends separately"),
            }
        }
    }

    #[cfg(feature = "unverified-commands")]
    fn publish_power(ui: &PowerUiRuntime, power: &PowerRuntime, display: &TrackingDisplay) {
        let model = display.model();
        let actions = power.actions();
        let row_actions = model
            .devices
            .iter()
            .map(|row| {
                actions.into_iter().flatten().find(|action| {
                    let PowerAction::Off { slot, .. } = action else {
                        return false;
                    };
                    display.device_in_slot(&model, *slot).as_ref() == Some(row)
                })
            })
            .collect();
        ui.publish(PowerSnapshot {
            display: model,
            power: power.view(),
            row_actions,
        });
    }

    fn log_transport(transport: &mut K4Transport, log: &mut AppLog) {
        for line in transport.take_logs() {
            log.write(format_args!("{line}"));
        }
    }

    fn hub_already_running(trial: Trial) -> String {
        format!("VIVE Hub が動いているため、{trial:?} の試験を開始できません。")
    }

    #[cfg(feature = "unverified-commands")]
    struct HubMonitor(Sender<()>);

    #[cfg(feature = "unverified-commands")]
    impl HubMonitor {
        fn start(
            safety: Arc<SendSafety>,
            clock: RuntimeClock,
            interval_ms: u64,
            trial: Trial,
        ) -> Result<Self, String> {
            let (cancel, stop) = mpsc::channel();
            let (ready, first_probe) = mpsc::sync_channel(1);
            thread::Builder::new()
                .name("openut-hub-monitor".to_owned())
                .spawn(move || {
                    let Ok(mut processes) = ProcessList::new() else {
                        return;
                    };
                    let guard = ServerGuard::default();
                    let mut ready = Some(ready);
                    monitor(
                        &safety,
                        interval_ms,
                        || clock.mono_us() / 1_000,
                        || {
                            let running = processes.server_running(&guard);
                            if let Some(ready) = ready.take() {
                                let _ = ready.send(running);
                            }
                            running
                        },
                        |delay| matches!(stop.recv_timeout(delay), Err(RecvTimeoutError::Timeout)),
                    );
                })
                .map_err(|_| "VIVE Hub の確認を開始できませんでした。".to_owned())?;
            // Keep the send loop idle until the monitor completes a clean initial check.
            match first_probe.recv() {
                Ok(false) => Ok(Self(cancel)),
                Ok(true) => Err(hub_already_running(trial)),
                Err(_) => Err("VIVE Hub の動作を確認できませんでした。".to_owned()),
            }
        }
    }

    #[cfg(feature = "unverified-commands")]
    impl Drop for HubMonitor {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }

    #[cfg(feature = "unverified-commands")]
    fn safety_stop_message(reason: SafetyReason) -> &'static str {
        match reason {
            SafetyReason::HubAppeared => {
                "VIVE Hub が動き始めたため、命令の送信を停止し、読み取りを続けます。VIVE Hub を終了してから、OpenUT を起動し直してください。"
            }
            SafetyReason::CaptureOverflow => {
                "受信報告が欠けたため、命令の送信を停止し、読み取りを続けます。送信を再開するには OpenUT を起動し直してください。"
            }
            SafetyReason::DongleRemoved => "ドングルとの接続が切れたため、送信を停止しました。",
        }
    }

    fn stop_requested(stop: &AtomicBool, console_stop: &ConsoleStop) -> bool {
        console_stop.requested() || stop.load(Ordering::Relaxed)
    }

    fn create_console_stop() -> Result<ConsoleStop, String> {
        ConsoleStop::install().map_err(|error| {
            format!(
                "Ctrl+C で終了する準備ができませんでした（{}）。",
                error.kind()
            )
        })
    }

    fn record_item(
        recording: &mut Option<Recording>,
        item: &CaptureItem,
        dropped_reports: u64,
        console: &mut impl Write,
        log: &mut AppLog,
    ) -> Result<(), String> {
        let Some(writer) = recording else {
            return Ok(());
        };
        let stamp = match item {
            CaptureItem::Report(report) => Stamp {
                mono_us: report.mono_us,
                wall_ms: report.wall_ms,
            },
            CaptureItem::Idle(stamp) => *stamp,
        };
        if writer.expired(stamp) {
            writer.set_dropped_reports(dropped_reports);
            return close_recording(recording.take(), stamp, EndReason::Duration, console, log);
        }
        match item {
            CaptureItem::Report(report) => writer.report(report),
            CaptureItem::Idle(_) => writer.tick(stamp),
        }
        .map_err(recording_error)
    }

    fn close_recording(
        recording: Option<Recording>,
        at: Stamp,
        reason: EndReason,
        console: &mut impl Write,
        log: &mut AppLog,
    ) -> Result<(), String> {
        let Some(recording) = recording else {
            return Ok(());
        };
        let destination = recording.finish(at, reason).map_err(recording_error)?;
        if reason == EndReason::Duration {
            report_notice(RECORDING_LIMIT_NOTICE, console, log)?;
        }
        report_notice(
            &format!("記録を保存しました。保存先は {destination} です。"),
            console,
            log,
        )?;
        report_notice(PRIVATE_RECORDING_NOTICE, console, log)
    }

    fn recording_error(error: io::Error) -> String {
        format!("記録を書き込めませんでした（{}）。", error.kind())
    }

    fn console_error(_: io::Error) -> String {
        "状態をコンソールに書き込めませんでした。".to_owned()
    }

    #[cfg(test)]
    #[test]
    fn measures_hub_process_check_time() {
        let guard = ServerGuard::default();
        let mut processes = ProcessList::new().expect("process list for timing");
        let _ = processes.server_running(&guard);
        let samples: [f64; 10] = std::array::from_fn(|_| {
            let start = Instant::now();
            let _ = processes.server_running(&guard);
            start.elapsed().as_secs_f64() * 1_000.0
        });
        let min = samples.into_iter().fold(f64::INFINITY, f64::min);
        let max = samples.into_iter().fold(0.0, f64::max);
        // Write directly to stdout so CI records timing even when this test succeeds.
        writeln!(
            io::stdout().lock(),
            "K4_HUB_PROBE_MS samples=10 min={min:.3} max={max:.3}"
        )
        .expect("write timing");
    }

    fn report_notice(
        message: &str,
        console: &mut impl Write,
        log: &mut AppLog,
    ) -> Result<(), String> {
        log.write(format_args!("{message}"));
        writeln!(console, "{message}")
            .map_err(|_| "状態をコンソールに書き込めませんでした。".to_owned())
    }

    fn install_console_stop(stop: &Arc<AtomicBool>) -> Result<(), String> {
        if io::stdin().is_terminal() {
            println!("終了するには Ctrl+C または Enter キーを押してください。");
            let stop = Arc::clone(stop);
            thread::Builder::new()
                .spawn(move || {
                    let mut input = String::new();
                    if io::stdin().read_line(&mut input).is_ok_and(|n| n > 0) {
                        stop.store(true, Ordering::Relaxed);
                    }
                })
                .map_err(|_| "コンソールから終了する準備ができませんでした。".to_owned())?;
        }
        Ok(())
    }

    #[derive(Clone, Copy)]
    struct RuntimeClock(Instant);

    impl RuntimeClock {
        fn mono_us(self) -> u64 {
            u64::try_from(self.0.elapsed().as_micros()).unwrap_or(u64::MAX)
        }
    }

    impl Clock for RuntimeClock {
        fn now(&mut self) -> Stamp {
            Stamp {
                mono_us: self.mono_us(),
                wall_ms: wall_time().0,
            }
        }
    }

    fn wall_time() -> LogTime {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        LogTime(i64::try_from(timestamp).unwrap_or(i64::MAX))
    }

    fn session_id() -> NonZeroU32 {
        let seed = (std::process::id(), wall_time().0);
        let hash = RandomState::new().hash_one(seed);
        NonZeroU32::new(hash as u32).unwrap_or(NonZeroU32::MIN)
    }

    pub(crate) struct AppLog(Option<File>);

    impl AppLog {
        pub(crate) fn open() -> Self {
            let file = env::var_os("LOCALAPPDATA").and_then(|root| {
                let folder = PathBuf::from(root).join("OpenUT/logs");
                fs::create_dir_all(&folder).ok()?;
                let date = wall_time().to_local(UtcOffset(0)).0;
                let name = format!(
                    "openut-{:04}{:02}{:02}.log",
                    date.year, date.month, date.day
                );
                OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(folder.join(name))
                    .ok()
            });
            Self(file)
        }

        pub(crate) fn write(&mut self, args: std::fmt::Arguments<'_>) {
            if let Some(file) = &mut self.0 {
                let _ = writeln!(file, "{} UTC {args}", wall_time());
            }
        }
    }

    struct Progress {
        display: TrackingDisplay,
        devices: usize,
        console_at: u64,
        log_at: u64,
    }

    impl Progress {
        fn new() -> Self {
            Self {
                display: TrackingDisplay::new(),
                devices: 0,
                console_at: 0,
                log_at: 0,
            }
        }

        fn announce_devices(&mut self, devices: &[DeviceEntry], log: &mut AppLog) {
            for device in devices.iter().skip(self.devices) {
                log.write(format_args!(
                    "トラッカーを追加しました（番号 {}）。",
                    device.device
                ));
            }
            self.devices = devices.len();
        }

        fn update(
            &mut self,
            at: u64,
            pipeline: &Pipeline,
            bridge: &BridgeOut,
            reader_dropped: u64,
            console: &mut impl Write,
            log: &mut AppLog,
        ) -> io::Result<()> {
            if at < self.console_at && at < self.log_at {
                return Ok(());
            }
            let stats = bridge.stats();
            let pipeline_stats = pipeline.stats();
            let rejected = pipeline_stats
                .malformed_reports
                .saturating_add(pipeline_stats.routing_capacity_poses);
            let counts = format!(
                "送信 {} 件 / 送信の破棄 {} 件 / 読み取りの破棄 {} 件 / 変換前に除外 {} 件（形式不正の報告 {} 件、デバイス上限 {} 件） / 無効な姿勢のサンプル {} 件 / 速度の検査で 0 にした姿勢 {} 件 / 角速度の検査で 0 にした姿勢 {} 件 / SteamVR に渡すデバイス {} 個",
                stats.sent,
                stats.dropped,
                reader_dropped,
                rejected,
                pipeline_stats.malformed_reports,
                pipeline_stats.routing_capacity_poses,
                pipeline_stats.invalid_pose_samples,
                pipeline_stats.zeroed_velocity_samples,
                pipeline_stats.zeroed_angular_velocity_samples,
                pipeline.device_count(),
            );
            let trackers = pipeline.status();
            if at >= self.console_at {
                self.console_at = at.saturating_add(CONSOLE_INTERVAL_US);
                for line in self.display.lines() {
                    writeln!(console, "{line}")?;
                }
                // Keep receive diagnostics, which can show silence before any disconnect report.
                for tracker in &trackers {
                    writeln!(console, "受信状況　{tracker}")?;
                }
                writeln!(console, "{counts}")?;
            }
            if at >= self.log_at {
                self.log_at = at.saturating_add(LOG_INTERVAL_US);
                let mut line = counts;
                let (name_rows, names_added) = pipeline.tracker_name_counts();
                let _ = write!(
                    line,
                    " / 名前の表 {name_rows} 行、この起動で追加 {names_added} 行"
                );
                for tracker in trackers {
                    let _ = write!(line, " / 受信状況　{tracker}");
                }
                log.write(format_args!("{line}"));
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod startup_tests {
    use super::*;
    use crate::config::{AngularVelocity, BridgeSettings};
    use crate::hub_camera_rate::CameraRate;

    #[test]
    fn startup_settings_report_the_resolved_values_on_one_line() {
        let bridge = BridgeSettings {
            send_velocity: true,
            angular_velocity: AngularVelocity::Body,
            extra_prediction_ms: 37,
        };
        for (trial, name) in [
            (None, "off"),
            (Some(Trial::K4), "K4"),
            (Some(Trial::K5), "K5"),
            (Some(Trial::K6), "K6"),
            (Some(Trial::W14), "W14"),
        ] {
            for rate in [CameraRate::Hz50, CameraRate::Hz60] {
                let line = effective_settings_line(bridge, trial, rate);
                assert_eq!(
                    line,
                    format!(
                        "起動時の設定　send_velocity=true angular_velocity=body extra_prediction_ms=37 --try={name} camera_fps={} Hz",
                        rate.fps()
                    )
                );
                assert_eq!(line.lines().count(), 1);
            }
        }
        assert_eq!(
            effective_settings_line(BridgeSettings::default(), None, CameraRate::Hz60),
            "起動時の設定　send_velocity=false angular_velocity=off extra_prediction_ms=0 --try=off camera_fps=60 Hz"
        );
    }
}
