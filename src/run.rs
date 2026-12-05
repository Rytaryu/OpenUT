//! Read-only tracker pipeline and its Windows runtime.

use std::path::PathBuf;

#[cfg(windows)]
mod calibration;
#[cfg(any(windows, test))]
mod capture;
#[cfg(any(windows, test))]
mod display;
#[cfg(all(any(windows, test), feature = "unverified-commands"))]
#[cfg_attr(not(windows), allow(dead_code))]
pub mod exit_io;
pub mod frequency;
#[cfg(any(windows, test))]
pub mod handoff;
#[cfg(any(windows, test))]
mod hub_status;
#[cfg(any(windows, test))]
mod k4;
#[cfg(any(windows, test))]
mod latency;
#[cfg(any(test, all(windows, feature = "unverified-commands")))]
pub mod pairing_io;
pub mod pipeline;
#[cfg(all(any(windows, test), feature = "unverified-commands"))]
#[cfg_attr(not(windows), allow(dead_code))]
pub mod trial_io;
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

/// Keep a callback installed while the original process waits for its child.
#[cfg(windows)]
pub fn hold_console_for_restart() -> Result<impl Drop, String> {
    stop_windows::ConsoleStop::install()
        .map_err(|_| "Ctrl+C で終了する準備ができませんでした。".to_owned())
}

/// Release the application's log handle again before handing ownership to a child.
#[cfg(windows)]
pub fn restart_notice(message: &str) {
    let line = message.replace('\n', "。");
    eprintln!("{line}");
    AppLog::open().write(format_args!("{line}"));
}

#[cfg(any(windows, test))]
fn effective_settings_line(
    bridge: crate::config::BridgeSettings,
    trial: Option<Trial>,
    camera_rate: crate::hub_camera_rate::CameraRate,
    wake: bool,
) -> String {
    let trial = trial.map_or("off", Trial::as_str);
    let angular_velocity = match bridge.angular_velocity {
        crate::config::AngularVelocity::Off => "off",
        crate::config::AngularVelocity::Body => "body",
    };
    format!(
        "起動時の設定　send_velocity={} angular_velocity={angular_velocity} extra_prediction_ms={} identify_wait_ms={} --try={trial} camera_fps={} Hz wake={wake}",
        bridge.send_velocity,
        bridge.extra_prediction_ms,
        bridge.identify_wait_ms,
        camera_rate.fps(),
    )
}

pub const TRIAL_UNAVAILABLE: &str =
    "この版には、確かめる前の命令が入っていないため、K4 を試せません。";
pub const PAIRING_TRIAL_UNAVAILABLE: &str =
    "この版には、確かめる前の命令が入っていないため、K5 を試せません。";
pub const SETUP_TRIAL_UNAVAILABLE: &str =
    "この版には、確かめる前の命令が入っていないため、K6 を試せません。";
pub const MVP_TRIAL_UNAVAILABLE: &str =
    "この版には、確かめる前の命令が入っていないため、MVP を試せません。";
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
            Trial::Mvp => MVP_TRIAL_UNAVAILABLE,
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

/// Preserve the bridge's single send attempt and measure only accepted pose packets.
#[cfg(any(windows, test))]
fn send_measured_packet<S: crate::bridge_out::DatagramSink>(
    bridge: &mut crate::bridge_out::BridgeOut<S>,
    packet: &openut_bridge::Packet,
    at_us: u64,
    pipeline: &pipeline::Pipeline,
    latency: &mut latency::PoseLatency,
) -> Option<latency::LatencySummary> {
    if bridge.send(packet)
        && let openut_bridge::Payload::Pose(pose) = &packet.payload
    {
        return latency.observe(at_us, pipeline.measured_pose_age_us(pose));
    }
    None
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
    use openut_runtime::operations::{BlockReason, Decision, Operation};
    #[cfg(feature = "unverified-commands")]
    use openut_runtime::pairing::PairingAction;
    #[cfg(feature = "unverified-commands")]
    use openut_runtime::setup::Failure;

    use super::Trial;
    use super::calibration::CalibrationRuntime;
    use super::capture::{CaptureItem, capture_prepared, drain_after_stop};
    use super::display::{TrackingDisplay, input::TrackerEvents};
    #[cfg(feature = "unverified-commands")]
    use super::exit_io::ExitUiRuntime;
    use super::frequency::FrequencySettings;
    use super::hub_status::HubStatus;
    use super::k4::K4Transport;
    #[cfg(feature = "unverified-commands")]
    use super::k4::{PowerSender, SetupSender};
    #[cfg(feature = "unverified-commands")]
    use super::pairing_io::{PairingRuntime, PairingSource, Tick, publish_display};
    use super::pipeline::Pipeline;
    #[cfg(feature = "unverified-commands")]
    use super::power_io::{PowerRuntime, PowerSnapshot, PowerUiRuntime};
    use super::recording::{PRIVATE_RECORDING_NOTICE, RECORDING_LIMIT_NOTICE, Recording};
    #[cfg(feature = "unverified-commands")]
    use super::send_safety::{
        SafetyReason, SendSafety, missing_dongle_reason, monitor, operation_gate, operation_state,
        pairing_allowed, pairing_block, power_allowed, power_block, setup_restart_required,
    };
    #[cfg(feature = "unverified-commands")]
    use super::setup_io::{SetupAction, SetupRuntime, SetupSnapshot, SetupUiRuntime, probe_source};
    use super::stop_windows::ConsoleStop;
    use crate::bridge_out::BridgeOut;
    use crate::config::{K4Settings, RunConfig};
    use crate::paths::{AppPaths, RestartHandoffFile, TrackerNamesFile, TrackerNamesLoadNotice};
    #[cfg(feature = "unverified-commands")]
    use openut_runtime::power::{PowerAction, PowerConfig, PowerInput, PowerOutput};

    const IDLE_POLL: Duration = Duration::from_millis(100);
    const SEND_POLL_MS: u64 = 10;
    const CONSOLE_INTERVAL_US: u64 = 1_000_000;
    const LOG_INTERVAL_US: u64 = 10_000_000;
    const TRACKER_NAMES_SAVE_NOTICE: &str = "トラッカーの名前の表を保存できませんでした。この起動では、新しいトラッカーには届いた順の名前を使います。";

    #[cfg(feature = "unverified-commands")]
    #[derive(Default)]
    struct TrialUi {
        pairing: Option<PairingRuntime>,
        setup: Option<SetupUiRuntime>,
        power: Option<PowerUiRuntime>,
        exit: Option<ExitUiRuntime>,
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
    pub(super) fn start_trial(
        options: super::RunOptions,
        pairing: PairingRuntime,
        setup: SetupUiRuntime,
        power: PowerUiRuntime,
        exit: ExitUiRuntime,
    ) -> Result<(), String> {
        start_internal(
            options,
            TrialUi {
                pairing: Some(pairing),
                setup: Some(setup),
                power: Some(power),
                exit: Some(exit),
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
        log.write(format_args!(
            "{}",
            crate::build_info::current().startup_line()
        ));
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
        let handoff_file = RestartHandoffFile::new(paths.tracker_names.as_deref());
        let result = run_with(
            RunSettings { config, frequency },
            options.trial,
            options.record,
            TrackerNamesFile::new(paths.tracker_names),
            handoff_file,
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
        handoff_file: RestartHandoffFile,
        log: &mut AppLog,
        #[cfg(feature = "unverified-commands")] ui: TrialUi,
    ) -> Result<(), String> {
        #[cfg(feature = "unverified-commands")]
        let TrialUi {
            mut pairing,
            setup: setup_ui,
            power: power_ui,
            exit: mut exit_ui,
        } = ui;
        let RunSettings { config, frequency } = settings;
        let (names, name_load_notice) = names_file.load();
        if let Some(notice) = name_load_notice {
            if notice == TrackerNamesLoadNotice::Busy {
                return Err(notice.message().to_owned());
            }
            report_notice(notice.message(), &mut io::stdout().lock(), log)?;
        }
        // Consume restart data before any probe can open the dongle.
        let (handoff, handoff_notices) = handoff_file.take(
            crate::restart::is_restarted(),
            crate::restart::current_generation(),
            wall_time().0,
            &names,
        );
        for notice in handoff_notices {
            report_notice(notice, &mut io::stdout().lock(), log)?;
        }
        let guard = ServerGuard::default();
        let mut processes =
            ProcessList::new().map_err(|_| "VIVE Hub の動作を確認できませんでした。".to_owned())?;
        let initially_running = processes.server_running(&guard);
        #[cfg(feature = "unverified-commands")]
        let startup_hub_running = initially_running;
        let console_stop = create_console_stop()?;
        #[cfg(feature = "unverified-commands")]
        let (initially_running, setup_source) = if let Some(pairing) = pairing.as_mut() {
            let source = wait_for_trial_source(
                pairing,
                setup_ui.as_ref(),
                power_ui.as_ref(),
                exit_ui.as_ref(),
                &console_stop,
                || {
                    probe_source(processes.server_running(&guard), || {
                        DeviceList::new()
                            .and_then(|devices| {
                                devices.open_dongle().map(|source| (devices, source))
                            })
                            .inspect_err(|error| log.write(format_args!("{error}")))
                            .ok()
                    })
                },
            )?;
            let Some(source) = source else {
                return Ok(());
            };
            (false, Some(source))
        } else {
            (initially_running, None)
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
            (Some(Trial::Mvp), true) => {
                "VIVE Hub のサーバーが停止しています。MVP の試験送信を準備します。"
            }
            (Some(Trial::W14), true) => {
                "VIVE Hub のサーバーが停止しています。W14 の試験送信を準備します。"
            }
            _ => hub.message(),
        };
        report_notice(startup, &mut io::stdout().lock(), log)?;
        #[cfg(feature = "unverified-commands")]
        let mut setup = if operation_scope.setup {
            Some(if setup_ui.is_some() {
                SetupRuntime::new(config.setup)
            } else {
                SetupRuntime::open(config.setup)
                    .map_err(|_| "K6 の試験には入力できるコンソールが必要です。".to_owned())?
            })
        } else {
            None
        };
        #[cfg(feature = "unverified-commands")]
        if let Some((setup, ui)) = setup.as_mut().zip(setup_ui.as_ref()) {
            setup.attach_ui(ui);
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
        #[cfg(feature = "unverified-commands")]
        let pairing_trial = pairing.is_some();
        #[cfg(not(feature = "unverified-commands"))]
        let pairing_trial = false;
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
        tracking.install_handoff(handoff);
        #[cfg(feature = "unverified-commands")]
        let mut power = operation_scope
            .power
            .then(|| PowerRuntime::new(PowerConfig::default()));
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
            Err(error) => return Err(error.to_string()),
        };
        let camera_rate = frequency.snapshot().rate;
        log.write(format_args!(
            "{}",
            super::effective_settings_line(config.bridge, trial_mode, camera_rate, config.k4.wake)
        ));
        log.write(format_args!(
            "K4 の設定　client_relink_max={}",
            config.k4.runtime.client_relink_max
        ));
        let mut transport = open_transport(
            config.k4,
            camera_rate,
            physical,
            trial_mode.unwrap_or(Trial::K4).scope(),
            &devices,
            tracking.current(),
            runtime_clock,
        )?
        .with_frequency(frequency);
        #[cfg(feature = "unverified-commands")]
        if let Some(exit) = &exit_ui {
            exit.sender_signal(transport.closed_signal());
        }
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
        progress.display.configure_connection_advice(
            config.k4.reconnect_hint_s.saturating_mul(1_000),
            trial_mode.is_some_and(|trial| trial.scope().operation_scope().pairing),
        );
        let mut console = io::stdout().lock();
        let calibration_origin = runtime_clock.0;
        let preparation_clock = runtime_clock;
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
                        .with_identify_wait_ms(config.bridge.identify_wait_ms)
                        .with_tracker_names(names, move |bytes| names_file.save(bytes));
                let calibration =
                    CalibrationRuntime::start(calibration_origin, config, startup_log);
                calibration.apply_to(&mut pipeline);
                Ok((
                    pipeline,
                    calibration,
                    startup_log,
                    preparation_clock.mono_us() / 1_000,
                ))
            },
            |(mut pipeline, mut calibration, log, reading_started_ms), stream, dropped| {
                let mut events = tracking.start(reading_started_ms);
                #[cfg(feature = "unverified-commands")]
                if power.is_some() {
                    for notice in progress
                        .display
                        .apply(reading_started_ms, events.iter().cloned())
                    {
                        writeln!(console, "{notice}").map_err(console_error)?;
                    }
                    events.retain(|output| !matches!(output, openut_runtime::Output::Event(_)));
                }

                #[cfg(feature = "unverified-commands")]
                if physical && trial_mode.is_some() && !startup_hub_running {
                    transport = transport
                        .with_wake(
                            runtime_clock.mono_us() / 1_000,
                            openut_runtime::wake::WakeConfig {
                                enabled: config.k4.wake,
                                watch_ms: config.k4.wake_watch_ms,
                                reply_ms: config.k4.wake_reply_ms,
                            },
                        )
                        .with_rewake(config.k4.rewake);
                }
                let mut pose_latency = super::latency::PoseLatency::new(runtime_clock.mono_us());
                let mut resume_shadow = false;
                let mut pending_capture = None;
                #[cfg(feature = "unverified-commands")]
                let mut observed_stop = false;
                #[cfg(feature = "unverified-commands")]
                let mut exit_selected_at = None;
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
                    #[cfg(feature = "unverified-commands")]
                    let mut setup_button_observation = None;
                    match &pending_capture {
                        Some(CaptureItem::Report(report)) => {
                            #[cfg(feature = "unverified-commands")]
                            transport.observe_wake_capture(report.mono_us);
                            #[cfg(feature = "unverified-commands")]
                            if setup.is_some() {
                                let (outputs, observation, button) =
                                    tracking.report_with_setup(report);
                                events.extend(outputs);
                                setup_observation = observation;
                                setup_button_observation =
                                    button.map(|input| (report.mono_us / 1_000, input));
                            } else {
                                events.extend(tracking.report(report));
                            }
                            #[cfg(not(feature = "unverified-commands"))]
                            events.extend(tracking.report(report));
                        }
                        Some(CaptureItem::Idle(at)) => {
                            #[cfg(feature = "unverified-commands")]
                            transport.observe_wake_capture(at.mono_us);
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
                        let (connected, unknown_host_wifi) = tracking.connection_advice_state();
                        progress.display.update_connection_runtime(
                            tracking
                                .connection_runtime_view()
                                .with_wake(transport.wake_view()),
                        );
                        for notice in progress.display.apply_with_connection_advice(
                            input_ms,
                            events.iter().cloned(),
                            hub.running(),
                            connected,
                            unknown_host_wifi,
                        ) {
                            writeln!(console, "{notice}").map_err(console_error)?;
                        }
                        power.observe_events(input_ms, &events);
                        events.retain(|output| !matches!(output, openut_runtime::Output::Event(_)));
                        power.update_connections(input_ms, &tracking);
                    }
                    // Publish tracker changes before writing files or processing bridge packets.
                    let now = runtime_clock.now();
                    let now_ms = now.mono_us / 1_000;
                    let was_active = transport.active();
                    let unix_s = u64::try_from(now.wall_ms).unwrap_or(0) / 1_000;
                    #[cfg(feature = "unverified-commands")]
                    if exit_selected_at.is_none()
                        && exit_ui.as_ref().is_some_and(ExitUiRuntime::power_requested)
                    {
                        exit_selected_at = Some(now_ms);
                        transport.prepare_power_exit();
                        if let Some(power) = power.as_mut() {
                            power.prepare_exit();
                        }
                        if let Some(setup) = setup.as_mut() {
                            setup.apply(now_ms, openut_runtime::setup::SetupInput::Cancel);
                            setup.set_gate(now_ms, openut_runtime::setup::SetupGate::default());
                        }
                        if matches!(
                            tracking.pairing_view().state,
                            openut_runtime::pairing::PairingState::Opening
                                | openut_runtime::pairing::PairingState::Open
                        ) {
                            events.extend(tracking.pairing_action(
                                now_ms,
                                PairingAction::Close,
                                pairing_allowed(
                                    safety.as_ref().and_then(|s| s.notice()),
                                    hub.running(),
                                    transport.active(),
                                ),
                            ));
                        }
                    }
                    #[cfg(feature = "unverified-commands")]
                    if exit_selected_at.is_some() && console_stop.requested() {
                        transport.begin_exit();
                        if let Some(power) = power.as_mut() {
                            power.stop(now_ms, None);
                        }
                        break Ok(());
                    }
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
                                    if exit_selected_at.is_some() && action != PairingAction::Close
                                    {
                                        continue;
                                    }
                                    if let PairingAction::Unpair { slot, .. } = &action {
                                        transport.note_unpair(now_ms, *slot);
                                    }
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
                                    events.extend(pairing.apply_action(
                                        now_ms,
                                        action,
                                        decision,
                                        &mut tracking,
                                    ));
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
                    let exiting = pairing.as_ref().is_some_and(PairingRuntime::exiting)
                        || setup_ui
                            .as_ref()
                            .is_some_and(SetupUiRuntime::quit_requested)
                        || power_ui
                            .as_ref()
                            .is_some_and(PowerUiRuntime::quit_requested);
                    #[cfg(feature = "unverified-commands")]
                    if exiting && exit_selected_at.is_none() {
                        transport.begin_exit();
                        if let Some(setup) = setup.as_mut() {
                            setup.apply(now_ms, openut_runtime::setup::SetupInput::Cancel);
                            setup.set_gate(now_ms, openut_runtime::setup::SetupGate::default());
                        }
                        if let Some(power) = power.as_mut() {
                            power.stop(now_ms, None);
                        }
                    }
                    #[cfg(feature = "unverified-commands")]
                    if let Some(power) = power.as_mut() {
                        // Check the Hub immediately before accepting a user action as well as in
                        // the independent monitor. The physical gate performs its own final check.
                        let mut action = power_ui.as_ref().and_then(PowerUiRuntime::next_action);
                        let preparing_exit = exit_selected_at.is_some() && !power.exit_started();
                        let hub_running = hub.running()
                            || (action.is_some() || preparing_exit)
                                && processes.server_running(&guard);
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
                        if let Some(selected) = exit_selected_at
                            && !power.exit_started()
                            && (matches!(
                                tracking.pairing_view().state,
                                openut_runtime::pairing::PairingState::Closed
                                    | openut_runtime::pairing::PairingState::Stopped
                                    | openut_runtime::pairing::PairingState::Full
                            ) || now_ms >= selected.saturating_add(4_000))
                        {
                            transport.begin_power_exit();
                            power.begin_exit(
                                now_ms,
                                operation_state(&tracking, setup.as_ref(), None).unpair,
                            );
                        }
                        while let Some(next) = action {
                            if exiting || exit_selected_at.is_some() {
                                action = power_ui.as_ref().and_then(PowerUiRuntime::next_action);
                                continue;
                            }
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
                        if power.exit_result().is_some() {
                            // Do not start an externally queued power intent after the result froze.
                            transport.begin_exit();
                        }
                    }
                    #[cfg(feature = "unverified-commands")]
                    let setup_action = setup_ui
                        .as_ref()
                        .and_then(SetupUiRuntime::next_action)
                        .filter(|_| exit_selected_at.is_none());
                    #[cfg(feature = "unverified-commands")]
                    if setup.is_none() && setup_action == Some(SetupAction::Start) {
                        let hub_running = hub.running() || processes.server_running(&guard);
                        let gate = operation_gate(
                            operation_scope,
                            safety.as_ref().and_then(|state| state.notice()),
                            hub_running,
                            true,
                            false,
                            tracking.has_attached(),
                        );
                        if let Decision::Block(reason) =
                            operation_state(&tracking, None, power.as_ref())
                                .decide(Operation::Setup, gate)
                            && let Some(ui) = &setup_ui
                        {
                            ui.reply_to_start(Err(super::setup_io::start_error(reason)));
                        }
                    }
                    #[cfg(feature = "unverified-commands")]
                    if let Some(setup) = setup.as_mut() {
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
                        let action = setup_action;
                        if action == Some(SetupAction::Cancel) {
                            setup.apply(now_ms, SetupInput::Cancel);
                        }
                        if let Some(input) = setup_observation {
                            setup.apply(now_ms, input);
                        }
                        let button_host = setup_button_observation
                            .and_then(|(at_ms, input)| setup.observe_button(at_ms, input));
                        let start = !exiting && action == Some(SetupAction::Start);
                        if start && let Some(ui) = &setup_ui {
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
                        let console_host = setup.poll_control_checked(now_ms, operations, || {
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
                        });
                        if let Some(host) = button_host.or(console_host) {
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
                    }
                    #[cfg(feature = "unverified-commands")]
                    let outputs = transport.step_with_operations(
                        now_ms,
                        unix_s,
                        &mut tracking,
                        std::mem::take(&mut events),
                        setup.as_mut().map(|flow| flow as &mut dyn SetupSender),
                        power.as_mut().map(|flow| flow as &mut dyn PowerSender),
                    );
                    #[cfg(feature = "unverified-commands")]
                    if let Some(setup) = setup.as_mut() {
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
                    }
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
                        transport.stop_after_notice_with_operations(
                            now_ms,
                            &mut tracking,
                            notice,
                            setup.as_mut().map(|flow| flow as &mut dyn SetupSender),
                            power.as_mut().map(|flow| flow as &mut dyn PowerSender),
                        );
                        if let Some(setup) = setup.as_mut() {
                            apply_setup_effects(
                                setup,
                                now_ms,
                                config,
                                &mut calibration,
                                &mut pipeline,
                                &mut progress.display,
                                log,
                            );
                        }
                        if notice.reason == SafetyReason::HubAppeared {
                            hub = HubStatus::new(true, Instant::now());
                        }
                        Some(safety_stop_message(notice.reason))
                    } else {
                        stop_message
                    };
                    log_transport(&mut transport, log);
                    for status in tracking.take_rf_status_logs() {
                        log.write(format_args!("{status}"));
                    }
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
                                #[cfg(feature = "unverified-commands")]
                                let reserved =
                                    setup.as_ref().is_some_and(SetupRuntime::reserves_buttons);
                                #[cfg(not(feature = "unverified-commands"))]
                                let reserved = false;
                                if !reserved {
                                    calibration.add_button(
                                        button.tracker,
                                        button.at,
                                        button.pressed,
                                    );
                                }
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
                    if let Some(notice) = pipeline.take_identity_notice() {
                        log.write(format_args!("{notice}"));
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
                        if !interrupted()
                            && let Some(summary) = super::send_measured_packet(
                                &mut bridge,
                                &packet,
                                runtime_clock.mono_us(),
                                &pipeline,
                                &mut pose_latency,
                            )
                        {
                            log.write(format_args!("{summary}"));
                        }
                    }
                    if interrupted() {
                        break Ok(());
                    }
                    if let Some(summary) = pose_latency.advance(runtime_clock.mono_us()) {
                        log.write(format_args!("{summary}"));
                    }
                    #[cfg(feature = "unverified-commands")]
                    if let Some(setup) = setup.as_mut() {
                        setup.print(now_ms, &mut console).map_err(console_error)?;
                    }
                    let (connected, unknown_host_wifi) = tracking.connection_advice_state();
                    for line in tracking.take_handoff_logs() {
                        report_notice(&line, &mut console, log)?;
                    }
                    progress.display.update_batteries(&tracking);
                    progress.display.update_connection_runtime(
                        tracking
                            .connection_runtime_view()
                            .with_wake(transport.wake_view()),
                    );
                    for notice in progress.display.apply_with_connection_advice(
                        now_ms,
                        outputs,
                        hub.running(),
                        connected,
                        unknown_host_wifi,
                    ) {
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
                    #[cfg(feature = "unverified-commands")]
                    if let Some(exit) = exit_ui.as_mut() {
                        let notice = safety.as_ref().and_then(|safety| safety.notice());
                        let can_power_off = openut_runtime::exit::should_confirm_exit(
                            operation_scope.power,
                            power_allowed(notice, hub.running(), transport.active()).err(),
                            notice.is_some(),
                            tracking.current().connections.iter().flatten().count(),
                        );
                        if let Some(power) = &power {
                            if power.exit_started() {
                                exit.freeze(power_snapshot(power, &progress.display));
                            }
                            exit.publish(
                                can_power_off,
                                progress.display.model(),
                                power.exit_result(),
                            );
                        } else {
                            exit.publish(false, progress.display.model(), None);
                        }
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
                if let Some(exit) = &exit_ui {
                    let prepared = pipeline
                        .tracker_names()
                        .map(|names| tracking.prepare_handoff(stopped_at, names))
                        .unwrap_or_default();
                    exit.prepare_handoff(crate::paths::RestartHandoffWrite::new(
                        handoff_file,
                        prepared,
                    ));
                }
                #[cfg(feature = "unverified-commands")]
                {
                    if let Some(setup) = setup.as_mut() {
                        setup.set_gate(stopped_at, openut_runtime::setup::SetupGate::default());
                    }
                    if let Some(power) = power.as_mut() {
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
                    }
                    transport.stop_with_operations(
                        stopped_at,
                        &mut tracking,
                        setup.as_mut().map(|flow| flow as &mut dyn SetupSender),
                        power.as_mut().map(|flow| flow as &mut dyn PowerSender),
                    );
                    let _ = transport.step_with_operations(
                        stopped_at,
                        0,
                        &mut tracking,
                        Vec::new(),
                        setup.as_mut().map(|flow| flow as &mut dyn SetupSender),
                        power.as_mut().map(|flow| flow as &mut dyn PowerSender),
                    );
                }
                #[cfg(feature = "unverified-commands")]
                if let Some(setup) = setup.as_mut() {
                    use openut_runtime::setup::{SetupInput, Stage, StartSent};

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
                }
                #[cfg(feature = "unverified-commands")]
                if let Some(power) = power.as_mut() {
                    apply_power_effects(power, &mut progress.display, power_ui.as_ref(), log);
                }
                #[cfg(feature = "unverified-commands")]
                if let Some(exit) = &exit_ui {
                    if let Some(result) = power.as_ref().and_then(PowerRuntime::exit_result) {
                        exit.publish(false, progress.display.model(), Some(result));
                    } else {
                        exit.unavailable(progress.display.model());
                    }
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
            return wait_for_trial_quit(
                (pairing, setup_ui.as_ref(), power_ui.as_ref()),
                exit_ui.as_ref(),
                &mut tracking,
                &console_stop,
                runtime_clock,
                || {
                    missing_dongle_reason(
                        safety.as_ref().and_then(|state| state.notice()),
                        processes.server_running(&guard),
                    )
                },
            );
        }
        result.and(finish)
    }

    #[cfg(feature = "unverified-commands")]
    fn blocked_trial_tick(
        at_ms: u64,
        ui: (
            &mut PairingRuntime,
            Option<&SetupUiRuntime>,
            Option<&PowerUiRuntime>,
        ),
        exit: Option<&ExitUiRuntime>,
        tracking: &mut TrackerEvents,
        display: &mut TrackingDisplay,
        reason: BlockReason,
        console_quit: bool,
    ) -> Result<bool, String> {
        let (pairing, setup, power) = ui;
        let mut outputs = tracking.set_pairing_allowed(at_ms, Err(pairing_block(reason)));
        match pairing.tick(at_ms, &tracking.pairing_view(), console_quit) {
            Tick::Actions(actions) => {
                for action in actions {
                    outputs.extend(pairing.apply_action(
                        at_ms,
                        action,
                        Decision::Block(reason),
                        tracking,
                    ));
                }
            }
            Tick::Stop => return Ok(false),
            Tick::CloseUnconfirmed => {
                return Err("ペアリングの受け付けを終了できたか確認できませんでした。".to_owned());
            }
        }
        if let Some(setup) = setup {
            while let Some(action) = setup.next_action() {
                if action == SetupAction::Start {
                    setup.reply_to_start(Err(super::setup_io::start_error(reason)));
                }
            }
        }
        if let Some(power) = power {
            while power.next_action().is_some() {
                power.blocked(power_block(reason));
            }
        }
        display.update_batteries(tracking);
        display.apply(at_ms, outputs);
        if let Some(exit) = exit {
            exit.unavailable(display.model());
        }
        publish_display(pairing, display.model(), tracking.pairing_view());
        Ok(true)
    }

    #[cfg(feature = "unverified-commands")]
    fn wait_for_trial_source(
        pairing: &mut PairingRuntime,
        setup: Option<&SetupUiRuntime>,
        power: Option<&PowerUiRuntime>,
        exit: Option<&ExitUiRuntime>,
        console_stop: &ConsoleStop,
        mut probe: impl FnMut() -> Result<(DeviceList, HidReportSource), Failure>,
    ) -> Result<Option<(DeviceList, HidReportSource)>, String> {
        let mut tracking = TrackerEvents::with_config(openut_runtime::Config::default());
        tracking.enable_pairing();
        let mut display = TrackingDisplay::new();
        let clock = Instant::now();
        loop {
            let reason = match probe() {
                Ok(source) => return Ok(Some(source)),
                Err(Failure::HubRunning) => BlockReason::HubRunning,
                Err(_) => BlockReason::DongleMissing,
            };
            let at_ms = u64::try_from(clock.elapsed().as_millis()).unwrap_or(u64::MAX);
            if !blocked_trial_tick(
                at_ms,
                (pairing, setup, power),
                exit,
                &mut tracking,
                &mut display,
                reason,
                console_stop.requested(),
            )? {
                return Ok(None);
            }
            thread::sleep(IDLE_POLL);
        }
    }

    #[cfg(feature = "unverified-commands")]
    fn wait_for_trial_quit(
        ui: (
            &mut PairingRuntime,
            Option<&SetupUiRuntime>,
            Option<&PowerUiRuntime>,
        ),
        exit: Option<&ExitUiRuntime>,
        tracking: &mut TrackerEvents,
        console_stop: &ConsoleStop,
        clock: RuntimeClock,
        mut reason: impl FnMut() -> BlockReason,
    ) -> Result<(), String> {
        let (pairing, setup, power) = ui;
        let mut display = TrackingDisplay::new();
        loop {
            let at_ms = clock.mono_us() / 1_000;
            if !blocked_trial_tick(
                at_ms,
                (pairing, setup, power),
                exit,
                tracking,
                &mut display,
                reason(),
                console_stop.requested(),
            )? {
                return Ok(());
            }
            thread::sleep(IDLE_POLL);
        }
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
            reach_angles: config.scan.reach_angles(),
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
                SetupOutput::Log(line) => log.write(format_args!("{line}")),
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
        runtime_clock: RuntimeClock,
    ) -> Result<K4Transport, String> {
        #[cfg(feature = "unverified-commands")]
        if trial {
            use crate::dongle_send::{SendGate, spawn_windows_worker};
            use openut_command::CameraRate;

            let endpoint = devices.dongle_path().map_err(|error| error.to_string())?;
            let gate = Arc::new(SendGate::new(current));
            let worker = spawn_windows_worker(Arc::clone(&gate), endpoint.to_owned(), move || {
                runtime_clock.mono_us()
            })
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
        let _ = (trial, devices, camera_rate, runtime_clock);
        Ok(K4Transport::shadow(config.send_gap_ms, current, scope))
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
                PowerOutput::ExitLog(line) => log.write(format_args!("{line}")),
                PowerOutput::Send(_) => unreachable!("power adapter stores sends separately"),
            }
        }
    }

    #[cfg(feature = "unverified-commands")]
    fn publish_power(ui: &PowerUiRuntime, power: &PowerRuntime, display: &TrackingDisplay) {
        ui.publish(power_snapshot(power, display));
    }

    #[cfg(feature = "unverified-commands")]
    fn power_snapshot(power: &PowerRuntime, display: &TrackingDisplay) -> PowerSnapshot {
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
        PowerSnapshot {
            display: model,
            power: power.view(),
            row_actions,
        }
    }

    fn log_transport(transport: &mut K4Transport, log: &mut AppLog) {
        for line in transport.take_logs() {
            log.write(format_args!("{line}"));
        }
        #[cfg(feature = "unverified-commands")]
        for line in transport.take_wake_logs() {
            log.write(format_args!("{line}"));
        }
    }

    fn hub_already_running(trial: Trial) -> String {
        format!(
            "VIVE Hub が動いているため、{} の試験を開始できません。",
            trial.as_str()
        )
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
                    " / 名前の表 {name_rows} 行、この起動で追加 {names_added} 行 / 名乗り待ちで渡さなかった姿勢 {} 件 / 電源を切る知らせのあとで渡さなかった姿勢 {} 件",
                    pipeline_stats.identify_wait_poses, pipeline_stats.departing_poses,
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
    use crate::config::{AngularVelocity, BridgeSettings, RunConfig};
    use crate::hub_camera_rate::CameraRate;

    #[test]
    fn startup_settings_report_the_resolved_values_on_one_line() {
        let bridge = BridgeSettings {
            send_velocity: true,
            angular_velocity: AngularVelocity::Body,
            extra_prediction_ms: 37,
            identify_wait_ms: 12_000,
        };
        for (trial, name) in [
            (None, "off"),
            (Some(Trial::K4), "K4"),
            (Some(Trial::K5), "K5"),
            (Some(Trial::K6), "K6"),
            (Some(Trial::W14), "W14"),
        ] {
            for rate in [CameraRate::Hz50, CameraRate::Hz60] {
                let line = effective_settings_line(bridge, trial, rate, true);
                assert_eq!(
                    line,
                    format!(
                        "起動時の設定　send_velocity=true angular_velocity=body extra_prediction_ms=37 identify_wait_ms=12000 --try={name} camera_fps={} Hz wake=true",
                        rate.fps()
                    )
                );
                assert_eq!(line.lines().count(), 1);
            }
        }
        assert_eq!(
            effective_settings_line(BridgeSettings::default(), None, CameraRate::Hz60, false),
            "起動時の設定　send_velocity=true angular_velocity=off extra_prediction_ms=0 identify_wait_ms=10000 --try=off camera_fps=60 Hz wake=false"
        );
    }

    #[test]
    fn startup_settings_report_default_disabled_and_invalid_velocity_options() {
        let (defaults, warning) = RunConfig::read(None);
        assert_eq!(warning, None);
        for (config, enabled) in [
            (defaults, true),
            (
                RunConfig::parse("[bridge]\nsend_velocity = false\n").unwrap(),
                false,
            ),
        ] {
            assert_eq!(
                effective_settings_line(config.bridge, None, CameraRate::Hz60, false),
                format!(
                    "起動時の設定　send_velocity={enabled} angular_velocity=off extra_prediction_ms=0 identify_wait_ms=10000 --try=off camera_fps=60 Hz wake=false"
                )
            );
        }
        let invalid = RunConfig::parse("[bridge]\nsend_velocity = 'invalid'\n").unwrap();
        assert_eq!(invalid.bridge, defaults.bridge);
        assert_eq!(
            effective_settings_line(invalid.bridge, None, CameraRate::Hz60, false),
            effective_settings_line(defaults.bridge, None, CameraRate::Hz60, false)
        );
    }
}
