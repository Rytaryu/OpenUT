//! Read-only tracker pipeline and its Windows runtime.

use std::path::PathBuf;

pub mod battery_notice;
#[cfg(windows)]
mod calibration;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) mod calibration_poll;
#[cfg(any(windows, test))]
mod capture;
#[cfg(any(windows, test))]
mod display;
pub mod estimate_io;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
pub mod exit_io;
mod feature_scope;
pub mod frequency;
#[cfg(any(windows, test))]
pub mod handoff;
#[cfg(any(windows, test))]
mod hub_status;
#[cfg(any(windows, test))]
mod k4;
#[cfg(any(windows, test))]
mod latency;
pub mod long_loss;
#[cfg(any(test, windows))]
pub mod pairing_io;
pub mod pipeline;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
pub mod trial_io;
pub use feature_scope::{
    FeatureSet, SelectedFeatures, enabled_features, operation_scope, prepare_options,
};
mod estimate;
#[cfg(test)]
mod estimate_config_tests;
#[cfg_attr(not(windows), allow(dead_code))]
mod estimate_prior;
#[cfg(test)]
mod estimate_prior_tests;
#[cfg(test)]
mod host_change_tests;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) mod motion;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
pub mod power_io;
#[cfg(any(windows, test))]
mod recording;
#[cfg(any(windows, test))]
mod send_safety;
#[cfg(test)]
mod setup_loss_tests;
#[cfg(test)]
mod standby_restart_tests;

pub mod setup_cue;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
pub mod setup_io;
#[cfg(windows)]
mod stop_windows;
#[cfg(windows)]
pub(crate) use windows::AppLog;

/// The run loop did not take a pressed operation: it has ended, or operations
/// are pressed faster than it takes them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ActionRejected;

#[derive(Default)]
pub struct RunOptions {
    pub config_path: Option<PathBuf>,
    /// Retains legacy CLI parsing; runtime recording is always enabled.
    pub record: bool,
    pub integrated: bool,
    pub autostart: bool,
    pub selection: Option<SelectedFeatures>,
}

#[cfg(any(windows, test))]
fn record_runtime_logs(
    outputs: &[openut_runtime::Output],
    mut record: impl FnMut(&openut_runtime::RuntimeLog),
) {
    for output in outputs {
        if let openut_runtime::Output::Log(line) = output {
            record(line);
        }
    }
}

#[cfg(any(windows, test))]
fn record_estimate_part_logs(pipeline: &mut pipeline::Pipeline, mut record: impl FnMut(&str)) {
    for line in pipeline.take_estimate_part_logs() {
        record(&line);
    }
    for line in pipeline.take_estimate_prior_logs() {
        record(&line);
    }
    for line in pipeline.take_role_restart_logs() {
        record(&line);
    }
}

/// Tells the estimator and the motion record which trackers became the host or
/// were started again, at the time of the captured input which is routed next.
#[cfg(any(windows, test))]
fn observe_role_starts(
    transport: &mut k4::K4Transport,
    pipeline: &mut pipeline::Pipeline,
    mut motion: Option<&mut motion::MainProducer>,
    at: openut_dongle::run::Stamp,
) {
    for (target, start) in transport.take_role_starts() {
        let device = match start {
            k4::RoleStart::NewHost => pipeline.host_changed(target.label, at.mono_us),
            k4::RoleStart::Repeated => pipeline.start_repeated(target.label, at.mono_us),
        };
        if let Some((motion, device)) = motion.as_mut().zip(device) {
            match start {
                k4::RoleStart::NewHost => motion.mark_host(device),
                k4::RoleStart::Repeated => motion.mark_restart(device),
            }
        }
    }
}

/// Carries setup's hold on map advice to every timer that counts tracking losses.
#[cfg(any(windows, test))]
fn suppress_setup_sync(
    pipeline: &mut pipeline::Pipeline,
    display: &mut display::TrackingDisplay,
    at_ms: u64,
    on: bool,
) {
    pipeline.set_long_loss_excluded(at_ms, on);
    display.set_sync_suppressed(at_ms, on);
}

#[cfg(any(windows, test))]
fn recording_epoch(now: openut_dongle::run::Stamp) -> openut_dongle::run::Stamp {
    openut_dongle::run::Stamp {
        mono_us: 0,
        wall_ms: now
            .wall_ms
            .saturating_sub(i64::try_from(now.mono_us / 1_000).unwrap_or(i64::MAX)),
    }
}

/// Console supervisors retain their callback; desktop supervisors need no console API.
#[cfg(windows)]
pub fn hold_console_for_restart(desktop: bool) -> Result<impl Drop, String> {
    stop_windows::ConsoleStop::for_desktop(desktop)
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
    config: crate::config::RunConfig,
    features: FeatureSet,
    camera_rate: crate::hub_camera_rate::CameraRate,
    wake: bool,
) -> String {
    let bridge = config.bridge;
    let features = if features == FeatureSet::none() {
        "なし".to_owned()
    } else {
        features.labels().join("、")
    };
    let angular_velocity = match bridge.angular_velocity {
        crate::config::AngularVelocity::Off => "off",
        crate::config::AngularVelocity::Body => "body",
        crate::config::AngularVelocity::Local => "local",
    };
    format!(
        "起動時の設定　send_velocity={} angular_velocity={angular_velocity} extra_prediction_ms={} identify_wait_ms={} features={features} camera_fps={} Hz wake={wake} body_rotation={} body_origin={}",
        bridge.send_velocity,
        bridge.extra_prediction_ms,
        bridge.identify_wait_ms,
        camera_rate.fps(),
        config.body_rotation,
        config.body_origin,
    )
}

pub fn run(config_path: Option<PathBuf>) -> Result<(), String> {
    run_with_options(RunOptions {
        config_path,
        ..RunOptions::default()
    })
}

pub fn run_with_options(options: RunOptions) -> Result<(), String> {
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
    pipeline: &mut pipeline::Pipeline,
    latency: &mut latency::PoseLatency,
    motion: Option<&mut crate::motion_record::Pose>,
    display: Option<&mut display::TrackingDisplay>,
) -> Option<latency::LatencySummary> {
    let sent = bridge.send(packet);
    if matches!(packet.payload, openut_bridge::Payload::Pose(_))
        && let Some(display) = display
    {
        display.update_estimation(pipeline.estimating_slots(), pipeline.runaway_slots());
    }
    if sent && let openut_bridge::Payload::Pose(pose) = &packet.payload {
        pipeline.note_pose_delivered(pose);
    }
    if let openut_bridge::Payload::Pose(pose) = &packet.payload {
        pipeline.learn_estimate_for_sent_device(pose.device);
    }
    if let Some(row) = motion
        && let openut_bridge::Payload::Pose(pose) = &packet.payload
        && row.dev == Some(pose.device)
    {
        row.out = Some(pose.into());
    }
    if sent && let openut_bridge::Payload::Pose(pose) = &packet.payload {
        return latency.observe(at_us, pipeline.measured_pose_age_us(pose));
    }
    None
}

/// A client/calibration reset can precede the next captured pose. Preserve it
/// until a real capture stamp exists so the main producer can order/count it.
#[cfg(any(windows, test))]
fn take_estimate_events_for_recording(
    pipeline: &mut pipeline::Pipeline,
    at: Option<openut_dongle::run::Stamp>,
    recording: bool,
) -> Vec<crate::motion_record::Est> {
    if recording && at.is_none() {
        Vec::new()
    } else {
        pipeline.take_estimate_events()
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

    use std::sync::mpsc::{self, Sender};
    use std::thread;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use openut_bridge::{DeviceEntry, MAX_DEVICES, Payload};
    use openut_core::notice::Notice;
    use openut_core::rules::R5Config;
    use openut_core::time::{LogTime, UtcOffset};
    use openut_dongle::guard::ServerGuard;
    use openut_dongle::process_windows::ProcessList;
    use openut_dongle::record::EndReason;
    use openut_dongle::run::{Clock, Stamp};
    use openut_dongle::source_windows::DeviceList;

    use openut_dongle::source_windows::HidReportSource;

    use openut_runtime::operations::{BlockReason, Decision, Operation};

    use openut_runtime::pairing::PairingAction;

    use openut_runtime::StandbyRestartEnd;
    use openut_runtime::setup::Failure;

    use super::battery_notice::NotifyControl;
    use super::calibration::CalibrationRuntime;
    use super::capture::{CaptureItem, capture_prepared, drain_after_stop};
    use super::display::{TrackingDisplay, input::TrackerEvents};
    use openut_command::{FeatureSet, Operation as Feature};

    use super::exit_io::ExitUiRuntime;
    use super::frequency::FrequencySettings;
    use super::hub_status::HubStatus;
    use super::k4::K4Transport;

    use super::k4::{PowerSender, SetupSender};

    use super::pairing_io::{PairingRuntime, PairingSource, Tick, publish_display};
    use super::pipeline::Pipeline;

    use super::power_io::{PowerRuntime, PowerSnapshot, PowerUiRuntime};
    use super::recording::{PRIVATE_RECORDING_NOTICE, Recording};

    use super::send_safety::{
        SafetyReason, SendSafety, missing_dongle_reason, monitor, operation_gate, operation_state,
        pairing_allowed, pairing_block, power_allowed, power_block, setup_restart_required,
    };

    use super::setup_io::{SetupAction, SetupRuntime, SetupSnapshot, SetupUiRuntime, probe_source};
    use super::stop_windows::ConsoleStop;
    use crate::bridge_out::BridgeOut;
    use crate::config::{K4Settings, RunConfig};
    use crate::notify::{DesktopToast, NoticeSink};
    use crate::paths::{AppPaths, RestartHandoffFile, TrackerNamesFile, TrackerNamesLoadNotice};

    use openut_runtime::power::{PowerAction, PowerConfig, PowerInput, PowerOutput};

    const IDLE_POLL: Duration = Duration::from_millis(100);
    const SEND_POLL_MS: u64 = 10;
    const CONSOLE_INTERVAL_US: u64 = 1_000_000;
    const LOG_INTERVAL_US: u64 = 10_000_000;
    const TRACKER_NAMES_SAVE_NOTICE: &str = "トラッカーの名前の表を保存できませんでした。この起動では、新しいトラッカーには届いた順の名前を使います。";

    #[derive(Default)]
    pub(super) struct RuntimeUi {
        pub(super) pairing: Option<PairingRuntime>,
        pub(super) setup: Option<SetupUiRuntime>,
        pub(super) power: Option<PowerUiRuntime>,
        pub(super) exit: Option<ExitUiRuntime>,
        pub(super) known_values: Option<Arc<std::sync::Mutex<crate::report::KnownValues>>>,
        pub(super) steamvr: Option<Arc<std::sync::Mutex<super::trial_io::SteamVrConnection>>>,
        pub(super) estimate: Option<super::estimate_io::EstimateControl>,
        pub(super) notify: Option<NotifyControl>,
    }

    struct RunSettings {
        config: RunConfig,
        frequency: FrequencySettings,
        notice_duration: Option<Duration>,
        battery_low_percent: u8,
        toast_icons: Option<PathBuf>,
        prior_path: Option<PathBuf>,
    }

    pub fn start(options: super::RunOptions) -> Result<(), String> {
        start_internal(options, RuntimeUi::default())
    }

    pub(super) fn start_integrated(
        options: super::RunOptions,
        ui: RuntimeUi,
    ) -> Result<(), String> {
        start_internal(options, ui)
    }

    fn start_internal(options: super::RunOptions, ui: RuntimeUi) -> Result<(), String> {
        let options = super::prepare_options(options);
        let features = super::enabled_features(&options);
        let paths = AppPaths::resolve(options.config_path.as_deref(), None);

        let frequency = ui
            .pairing
            .as_ref()
            .map(PairingRuntime::frequency)
            .or_else(|| ui.setup.as_ref().map(SetupUiRuntime::frequency))
            .or_else(|| ui.power.as_ref().map(PowerUiRuntime::frequency));
        let frequency =
            frequency.unwrap_or_else(|| FrequencySettings::open(paths.config.as_deref()));
        let mut log = AppLog::open();
        log.write(format_args!(
            "{}",
            crate::build_info::current().startup_line()
        ));

        log.write(format_args!("OpenUT を起動します。"));
        let (config, warning) = RunConfig::read(paths.config.as_deref());
        let (watch_config, _) = crate::config::WatchConfig::read(paths.config.as_deref());
        // The switches can be turned on later, so prepare the VR outlet either way.
        let notice_duration = ui
            .notify
            .is_some()
            .then(|| Duration::from_secs(watch_config.steamvr_show_s));
        if let Some(warning) = warning {
            if matches!(
                warning,
                crate::config::ConfigWarning::BridgeMotion
                    | crate::config::ConfigWarning::Estimate
                    | crate::config::ConfigWarning::RecordMotion
            ) {
                report_notice(warning.message(), &mut io::stdout().lock(), &mut log)?;
            } else {
                log.write(format_args!("{}", warning.message()));
            }
        }
        if !options.integrated
            && let Some(notice) = crate::driver_reg::hub_driver()
                .ok()
                .and_then(|driver| driver.startup_notice())
        {
            report_notice(notice, &mut io::stdout().lock(), &mut log)?;
        }
        let handoff_file = RestartHandoffFile::new(paths.tracker_names.as_deref());
        let result = run_with(
            RunSettings {
                config,
                frequency,
                notice_duration,
                battery_low_percent: watch_config.engine.notice.battery_low_percent,
                toast_icons: paths.toast_icon_dir(),
                prior_path: paths.estimate_prior,
            },
            features,
            TrackerNamesFile::new(paths.tracker_names),
            handoff_file,
            &mut log,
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
        features: FeatureSet,
        mut names_file: TrackerNamesFile,
        handoff_file: RestartHandoffFile,
        log: &mut AppLog,
        ui: RuntimeUi,
    ) -> Result<(), String> {
        let RuntimeUi {
            mut pairing,
            setup: setup_ui,
            power: power_ui,
            exit: mut exit_ui,
            known_values: report_known_values,
            steamvr: steamvr_ui,
            estimate: estimate_ui,
            notify: notify_ui,
        } = ui;
        let RunSettings {
            config,
            frequency,
            notice_duration,
            battery_low_percent,
            toast_icons,
            prior_path,
        } = settings;
        let mut toast = LazyToast {
            icons: toast_icons,
            toast: None,
        };
        let mut firmware_notices = crate::verified::FirmwareNotices::new(
            crate::verified::Verified::embedded()
                .map_err(|_| "確かめたファームウェアの一覧を読み取れませんでした。".to_owned())?,
        );
        let mut private_report_values = crate::report::KnownValues::default();
        let mut private_report_decoder = openut_dongle::decode::Decoder::default();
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

        let startup_hub_running = initially_running;
        let desktop = pairing.is_some();
        let console_stop = create_console_stop(desktop)?;

        let (initially_running, setup_source) = if let Some(pairing) = pairing.as_mut() {
            let source = wait_for_desktop_source(
                pairing,
                setup_ui.as_ref(),
                power_ui.as_ref(),
                exit_ui.as_ref(),
                &console_stop,
                || {
                    probe_source(
                        features != FeatureSet::none() && processes.server_running(&guard),
                        || {
                            DeviceList::new()
                                .and_then(|devices| {
                                    devices.open_dongle().map(|source| (devices, source))
                                })
                                .inspect_err(|error| log.write(format_args!("{error}")))
                                .ok()
                        },
                    )
                },
            )?;
            let Some(source) = source else {
                return Ok(());
            };
            (false, Some(source))
        } else {
            (initially_running, None)
        };
        let mut runtime_clock = RuntimeClock(Instant::now());
        let mut hub = HubStatus::new(initially_running, Instant::now());
        let physical = features != FeatureSet::none() && !initially_running;

        let operation_scope = super::operation_scope(features);
        report_notice(hub.message(), &mut io::stdout().lock(), log)?;

        let mut setup = operation_scope
            .setup
            .then(|| SetupRuntime::new(config.setup));

        if let Some((setup, ui)) = setup.as_mut().zip(setup_ui.as_ref()) {
            setup.attach_ui(ui);
        }
        let mut bridge = BridgeOut::bind(config.port)
            .map_err(|error| format!("SteamVR への送信を準備できません（{}）。", error.kind()))?;

        let stop = setup_ui
            .as_ref()
            .map(SetupUiRuntime::stop_flag)
            .or_else(|| power_ui.as_ref().map(PowerUiRuntime::stop_flag));
        let stop = stop.unwrap_or_else(|| Arc::new(AtomicBool::new(false)));

        if !desktop {
            install_console_stop(&stop)?;
        }
        if stop_requested(&stop, &console_stop) {
            return Ok(());
        }
        let mut tracking = make_tracker(config.k4, physical, features);
        tracking.install_handoff(handoff);

        let mut power = operation_scope
            .power
            .then(|| PowerRuntime::new(PowerConfig::default()));

        if pairing.is_some() {
            tracking.enable_pairing();
        }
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
            super::effective_settings_line(config, features, camera_rate, config.k4.wake)
        ));
        log.write(format_args!(
            "K4 の設定　client_relink_max={} standby_restart_s={}",
            config.k4.runtime.client_relink_max,
            config.k4.runtime.standby_restart_ms / 1_000
        ));
        let mut transport = open_transport(
            config.k4,
            camera_rate,
            physical,
            features,
            &devices,
            tracking.current(),
            runtime_clock,
        )?
        .with_frequency(frequency);

        if let Some(exit) = &exit_ui {
            exit.sender_signal(transport.closed_signal());
        }

        let safety = physical.then(|| Arc::new(SendSafety::new(transport.safety_gate())));

        let _monitor = safety
            .as_ref()
            .map(|safety| {
                HubMonitor::start(Arc::clone(safety), runtime_clock, config.k4.hub_check_ms)
            })
            .transpose()?;

        let source = PairingSource::new(
            source,
            safety
                .as_ref()
                .filter(|_| pairing.is_some() || setup_ui.is_some() || power_ui.is_some())
                .cloned(),
            move || runtime_clock.mono_us() / 1_000,
        );
        // Both private recordings use the reader/SteamVR runtime epoch, including
        // reports captured while SteamVR is still starting.
        let recording_at = super::recording_epoch(runtime_clock.now());
        let mut recording = match env::var_os("LOCALAPPDATA") {
            None => {
                log.write(format_args!(
                    "記録の保存先が見つからないため、記録を取りません。"
                ));
                None
            }
            Some(local) => match devices.dongle() {
                Ok(device) => match Recording::open(
                    &PathBuf::from(local),
                    recording_at,
                    device,
                    initially_running,
                ) {
                    Ok(recording) => {
                        if !desktop {
                            writeln!(io::stdout().lock(), "{PRIVATE_RECORDING_NOTICE}")
                                .map_err(console_error)?;
                        }
                        Some(recording)
                    }
                    Err(error) => {
                        log.write(format_args!(
                            "記録を開始できなかったため、記録を取りません（{:?}）。",
                            error.kind()
                        ));
                        None
                    }
                },
                Err(_) => {
                    log.write(format_args!(
                        "記録に使うドングルの情報を読めないため、記録を取りません。"
                    ));
                    None
                }
            },
        };
        let motion_dongle_session = recording.as_ref().map(Recording::session_name);
        if !config.record_motion
            && let Some(local) = env::var_os("LOCALAPPDATA")
            && let Err(error) =
                super::motion::MotionRecording::cleanup_existing(&PathBuf::from(local))
        {
            log.write(format_args!(
                "動きの記録の整理を開始できません（{:?}）。",
                error.kind()
            ));
        }
        let recorded_dropped = AtomicU64::new(0);
        let on_overflow = |stamp: Stamp| {
            if let Some(safety) = &safety {
                safety.trip(stamp.mono_us / 1_000, SafetyReason::CaptureOverflow);
            }
            recorded_dropped.fetch_add(1, Ordering::Relaxed);
        };

        // Prepare the output consumer before the reader can fill its bounded
        // queue. SteamVR and dashboard startup can take longer than that queue.
        let mut progress = Progress::new(battery_low_percent, notice_duration);
        progress.display.configure_connection_advice(
            config.k4.reconnect_hint_s.saturating_mul(1_000),
            operation_scope.pairing,
        );
        let mut console = io::stdout().lock();
        let calibration_origin = runtime_clock.0;
        let preparation_clock = runtime_clock;
        let prior_started_unix_s = u64::try_from(runtime_clock.now().wall_ms / 1_000).unwrap_or(0);
        let startup_log = &mut *log;
        let mut finished_pipeline = None;
        let result = capture_prepared(
            source,
            runtime_clock,
            &stop,
            on_overflow,
            || {
                let (prior_store, prior, prior_notice) =
                    super::estimate_prior::EstimatePrior::start(
                        config.estimate,
                        prior_path,
                        prior_started_unix_s,
                    );
                if let Some(notice) = prior_notice {
                    startup_log.write(format_args!("{}", notice.message()));
                }
                let mut pipeline = Pipeline::from_config(session_id(), 0, config)
                    .with_estimate_prior(prior_store, prior)
                    .with_tracker_names(names, move |bytes| names_file.save(bytes));
                let mut motion_recording = None;
                let mut motion_open_error = None;
                let calibration = CalibrationRuntime::start(
                    calibration_origin,
                    config,
                    notice_duration,
                    startup_log,
                    |flow| {
                        let (axis, calibration) = flow.active();
                        let present = flow.has_active_calibration();
                        pipeline.set_recorded_calibration(axis, present.then_some(calibration));
                        if !config.record_motion {
                            return None;
                        }
                        let local = env::var_os("LOCALAPPDATA")
                            .map(PathBuf::from)
                            .unwrap_or_default();
                        let settings = super::motion::settings(config);
                        match super::motion::MotionRecording::open(
                            &local,
                            recording_at,
                            motion_dongle_session,
                            settings,
                            pipeline.motion_space(
                                recording_at.mono_us,
                                crate::motion_record::SpaceCause::Start,
                            ),
                        ) {
                            Ok(writer) => {
                                motion_recording = Some(writer);
                                pipeline.enable_motion_recording();
                                motion_recording.as_mut().map(|writer| writer.client())
                            }
                            Err(error) => {
                                motion_open_error = Some(error.kind());
                                None
                            }
                        }
                    },
                );
                if let Some(kind) = motion_open_error {
                    startup_log.write(format_args!(
                        "動きの記録を開始できなかったため、記録を取りません（{kind:?}）。"
                    ));
                }
                calibration.apply_to(&mut pipeline);
                let motion_main = motion_recording.as_mut().map(|writer| writer.main());
                Ok((
                    pipeline,
                    calibration,
                    startup_log,
                    preparation_clock.mono_us() / 1_000,
                    motion_recording,
                    motion_main,
                ))
            },
            |(
                mut pipeline,
                mut calibration,
                log,
                reading_started_ms,
                motion_recording,
                mut motion_main,
            ),
             stream,
             dropped| {
                let mut motion_console_announced = false;
                let mut events = tracking.start(reading_started_ms);
                log_firmware_notices(&mut firmware_notices, &events, log);

                if power.is_some() {
                    for notice in progress
                        .display
                        .apply(reading_started_ms, events.iter().cloned())
                    {
                        writeln!(console, "{notice}").map_err(console_error)?;
                    }
                    events.retain(|output| !matches!(output, openut_runtime::Output::Event(_)));
                }

                if physical && features.contains(Feature::Tracking) && !startup_hub_running {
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

                let mut observed_stop = false;

                let mut exit_selected_at = None;
                let interrupted =
                    || stop.load(Ordering::Relaxed) || (!desktop && console_stop.requested());
                let run: Result<(), String> = (|| loop {
                    if interrupted() {
                        break Ok(());
                    }
                    if let Some(shared) = &steamvr_ui
                        && let Ok(mut state) = shared.lock()
                    {
                        state.observe(calibration.client_state());
                    }
                    if !transport.active()
                        && let Some(message) =
                            hub.poll(Instant::now(), || processes.server_running(&guard))
                    {
                        report_notice(message, &mut console, log)?;
                    }

                    let calibration_allowed = !calibration.has_pending_setup_invalidation()
                        && !setup.as_ref().is_some_and(SetupRuntime::blocks_calibration);
                    let button_start_allowed = calibration_allowed && !hub.running();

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
                            .poll(
                                &mut pipeline,
                                || progress.display.calibration_rows(&tracking.pairing_view()),
                                &mut console,
                                log,
                            )
                            .map_err(console_error)?;
                    } else {
                        calibration.service_notice(log);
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

                    if let Some(notify) = &notify_ui {
                        let switches = notify.snapshot();
                        progress.display.set_steamvr_running(
                            calibration.steamvr_shows_notices(switches.steamvr),
                        );
                        progress.display.set_standby_notices(
                            super::battery_notice::standby_notices_allowed(
                                switches,
                                calibration.client_state(),
                                setup.as_ref().is_some_and(SetupRuntime::blocks_calibration),
                            ),
                        );
                    }

                    let mut setup_observation = None;

                    let mut setup_button_observation = None;
                    match &pending_capture {
                        Some(CaptureItem::Report(report)) => {
                            if private_report_values
                                .observe_report(&mut private_report_decoder, report)
                                && let Some(shared) = &report_known_values
                                && let Ok(mut values) = shared.lock()
                            {
                                *values = private_report_values.clone();
                            }
                            if let Some(notice) = firmware_notices.observe_nav1_report(report) {
                                log_firmware_notice(notice, log);
                            }
                            transport.observe_wake_capture(report.mono_us);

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
                        }
                        Some(CaptureItem::Idle(at)) => {
                            transport.observe_wake_capture(at.mono_us);
                            events.extend(tracking.advance_to(at.mono_us / 1_000))
                        }
                        None => {}
                    }
                    if interrupted() {
                        break Ok(());
                    }

                    log_firmware_notices(&mut firmware_notices, &events, log);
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

                    if exit_selected_at.is_some() && console_stop.requested() {
                        transport.begin_exit();
                        if let Some(power) = power.as_mut() {
                            power.stop(now_ms, None);
                        }
                        break Ok(());
                    }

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

                    let exiting = pairing.as_ref().is_some_and(PairingRuntime::exiting)
                        || setup_ui
                            .as_ref()
                            .is_some_and(SetupUiRuntime::quit_requested)
                        || power_ui
                            .as_ref()
                            .is_some_and(PowerUiRuntime::quit_requested);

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

                    let setup_action = setup_ui
                        .as_ref()
                        .and_then(SetupUiRuntime::next_action)
                        .filter(|_| exit_selected_at.is_none());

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

                    if let Some(setup) = setup.as_mut() {
                        use openut_runtime::setup::{SetupGate, SetupInput};

                        let notice = safety.as_ref().and_then(|safety| safety.notice());
                        let gate = SetupGate {
                            feature_enabled: was_active && notice.is_none(),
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
                                        feature_enabled: false,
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
                        if let Some(host) = button_host {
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

                    let outputs = transport.step_with_operations(
                        now_ms,
                        unix_s,
                        &mut tracking,
                        std::mem::take(&mut events),
                        setup.as_mut().map(|flow| flow as &mut dyn SetupSender),
                        power.as_mut().map(|flow| flow as &mut dyn PowerSender),
                    );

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
                    let stop_message = (was_active && !transport.active())
                        .then_some("K4 の送り口を停止しました。読み取りを続けます。");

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
                            features,
                        );
                        resume_shadow = false;
                    }
                    if let Some(control) = &estimate_ui {
                        for mode in control.take_pending() {
                            pipeline.set_estimate_mode(mode, runtime_clock.mono_us());
                            calibration.set_estimate_enabled(
                                mode == crate::config::EstimateMode::Estimate,
                            );
                            if let Some(main) = &mut motion_main {
                                main.mark_estimate_mode(mode);
                            }
                            log.write(format_args!("{}", super::estimate_io::mode_log(mode)));
                        }
                    }
                    for update in calibration.reference_updates() {
                        pipeline.observe_reference_update(update);
                    }
                    let item = pending_capture.take();
                    let motion_at = match &item {
                        Some(CaptureItem::Report(report)) => Some(Stamp {
                            mono_us: report.mono_us,
                            wall_ms: report.wall_ms,
                        }),
                        Some(CaptureItem::Idle(at)) => Some(*at),
                        None => None,
                    };
                    if let Some(item) = &item {
                        record_item(
                            &mut recording,
                            item,
                            recorded_dropped.load(Ordering::Relaxed),
                            &mut console,
                            log,
                        )?;
                    }
                    if let Some(at) = motion_at {
                        super::observe_role_starts(
                            &mut transport,
                            &mut pipeline,
                            motion_main.as_mut(),
                            at,
                        );
                    }
                    // Losses which setup causes are left out of both counts.
                    tracking.set_losses_excluded(pipeline.long_loss_excluded());
                    let role_view = tracking.connection_runtime_view();
                    pipeline.set_long_loss_host_slot(
                        role_view
                            .host
                            .or(role_view.inherited_host)
                            .map(openut_runtime::Slot::number),
                    );
                    let (at, packets) = match item {
                        Some(CaptureItem::Report(report)) => {
                            let (packets, sample) =
                                pipeline.report_with_sample(&report, runtime_clock.mono_us());
                            let motion = pipeline.take_tracker_motion();
                            if let Some(motion) = motion {
                                calibration.observe_tracker_motion(motion);
                            }
                            if let Some(button) = pipeline.take_tracker_button() {
                                let reserved =
                                    setup.as_ref().is_some_and(SetupRuntime::reserves_buttons);
                                if !reserved {
                                    calibration.add_button(
                                        button.tracker,
                                        button.at,
                                        button.pressed,
                                    );
                                }
                            }
                            if let Some((tracker, sample)) = sample {
                                calibration.add_tracker(tracker, sample, motion);
                            }
                            (report.mono_us, packets)
                        }
                        Some(CaptureItem::Idle(at)) => {
                            (at.mono_us, pipeline.advance_to(at.mono_us))
                        }
                        None => (runtime_clock.mono_us(), Vec::new()),
                    };
                    for line in pipeline.take_long_loss_logs() {
                        log.write(format_args!("{line}"));
                    }
                    for line in pipeline.take_rotation_only_logs() {
                        log.write(format_args!("{line}"));
                    }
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
                    let mut motion_pose = pipeline.take_motion_pose();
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
                                &mut pipeline,
                                &mut pose_latency,
                                motion_pose.as_mut(),
                                Some(&mut progress.display),
                            )
                        {
                            log.write(format_args!("{summary}"));
                        }
                    }
                    // Idle/reset batches may contain no pose packet to publish.
                    progress
                        .display
                        .update_estimation(pipeline.estimating_slots(), pipeline.runaway_slots());
                    super::record_estimate_part_logs(&mut pipeline, |line| {
                        log.write(format_args!("{line}"));
                    });
                    let estimate_events = super::take_estimate_events_for_recording(
                        &mut pipeline,
                        motion_at,
                        motion_main.is_some(),
                    );
                    if let Some(row) = &mut motion_pose
                        && row.out.is_none()
                    {
                        row.dev = None;
                    }
                    if let Some((main, motion_at)) = motion_main.as_mut().zip(motion_at) {
                        if let Some(space) = pipeline.take_motion_space(at) {
                            main.mark_space(space);
                        }
                        main.flush_with_est(motion_at, motion_pose, estimate_events);
                    }
                    if let Some(writer) = &motion_recording {
                        for notice in writer.notices() {
                            log.write(format_args!("{notice}"));
                        }
                        if writer.take_started() && !motion_console_announced {
                            motion_console_announced = true;
                            if !desktop {
                                writeln!(console, "{}", super::motion::PRIVATE_MOTION_NOTICE)
                                    .map_err(console_error)?;
                            }
                        }
                    }
                    if interrupted() {
                        break Ok(());
                    }
                    if let Some(summary) = pose_latency.advance(runtime_clock.mono_us()) {
                        log.write(format_args!("{summary}"));
                    }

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
                    super::record_runtime_logs(&outputs, |line| log.write(format_args!("{line}")));
                    for notice in progress.display.apply_with_connection_advice(
                        now_ms,
                        outputs,
                        hub.running(),
                        connected,
                        unknown_host_wifi,
                    ) {
                        writeln!(console, "{notice}").map_err(console_error)?;
                    }
                    if let Some(notify) = &notify_ui {
                        deliver_notices(
                            notify,
                            &mut progress.display,
                            &tracking,
                            &mut calibration,
                            &mut toast,
                            log,
                        );
                    }

                    let setup_flow = setup.as_ref().map(SetupRuntime::flow);
                    progress.display.update_map_and_calibration(
                        tracking.host_map(),
                        calibration.usable_for_current_space(),
                        calibration.is_calibrating(),
                        setup_flow,
                    );

                    if let Some(pairing) = pairing.as_mut() {
                        let open_available = super::pairing_io::open_available(
                            operation_state(&tracking, setup.as_ref(), power.as_ref()),
                            operation_gate(
                                operation_scope,
                                safety.as_ref().and_then(|state| state.notice()),
                                hub.running(),
                                transport.active(),
                                false,
                                tracking.has_attached(),
                            ),
                            exit_selected_at.is_some(),
                        );
                        publish_display(
                            pairing,
                            progress.display.model(),
                            tracking.pairing_view(),
                            open_available,
                        );
                    }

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

                    if let Some((ui, power)) = power_ui.as_ref().zip(power.as_ref()) {
                        publish_power(ui, power, &progress.display);
                    }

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
                let loss_end = if safety
                    .as_ref()
                    .and_then(|state| state.notice())
                    .is_some_and(|notice| notice.reason == SafetyReason::DongleRemoved)
                {
                    super::long_loss::EndReason::Disconnected
                } else {
                    super::long_loss::EndReason::Shutdown
                };
                pipeline.finish_long_losses(stopped_at, loss_end);
                for line in pipeline.take_long_loss_logs() {
                    log.write(format_args!("{line}"));
                }
                let restart_end = match loss_end {
                    super::long_loss::EndReason::Disconnected => StandbyRestartEnd::Disconnected,
                    _ => StandbyRestartEnd::Shutdown,
                };
                super::record_runtime_logs(
                    &tracking.finish_standby_restarts(stopped_at, restart_end),
                    |line| log.write(format_args!("{line}")),
                );
                pipeline.finish_rotation_only_losses(loss_end);
                for line in pipeline.take_rotation_only_logs() {
                    log.write(format_args!("{line}"));
                }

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
                            calibration.is_calibrating(),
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

                if let Some(power) = power.as_mut() {
                    apply_power_effects(power, &mut progress.display, power_ui.as_ref(), log);
                }

                if let Some(exit) = &exit_ui {
                    if let Some(result) = power.as_ref().and_then(PowerRuntime::exit_result) {
                        exit.publish(false, progress.display.model(), Some(result));
                    } else {
                        exit.unavailable(progress.display.model());
                    }
                }
                stop.store(true, Ordering::Relaxed);

                if !observed_stop
                    && let Some(notice) = safety.as_ref().and_then(|state| state.notice())
                {
                    transport.record_stop_notice(notice);
                }
                log_transport(&mut transport, log);
                if let Some(control) = &estimate_ui {
                    control.close();
                    for mode in control.take_pending() {
                        log.write(format_args!("{}", super::estimate_io::mode_log(mode)));
                        if let Some(main) = &mut motion_main {
                            main.mark_estimate_mode(mode);
                        }
                    }
                }
                if let Some(main) = &mut motion_main {
                    // Shutdown only records unrouted captures. They never use
                    // a pending choice, so they cannot establish its timestamp.
                    main.discard_settings();
                }
                let result = run.and_then(|()| {
                    if recording.is_some() || motion_main.is_some() {
                        drain_after_stop(&stop, &stream, pending_capture, |item| {
                            record_item(
                                &mut recording,
                                item,
                                recorded_dropped.load(Ordering::Relaxed),
                                &mut console,
                                log,
                            )?;
                            if let Some(main) = &mut motion_main {
                                let (at, pose) = match item {
                                    CaptureItem::Report(report) => {
                                        let at = Stamp {
                                            mono_us: report.mono_us,
                                            wall_ms: report.wall_ms,
                                        };
                                        let pose = pipeline.unrouted_motion_report(report);
                                        (at, pose)
                                    }
                                    CaptureItem::Idle(at) => (*at, None),
                                };
                                if let Some(space) = pipeline.take_motion_space(at.mono_us) {
                                    main.mark_space(space);
                                }
                                main.flush(at, pose);
                            }
                            Ok(())
                        })?;
                    }
                    Ok(())
                });
                calibration.finish(log);
                drop(calibration);
                super::record_estimate_part_logs(&mut pipeline, |line| {
                    log.write(format_args!("{line}"));
                });
                if let Some(main) = &mut motion_main {
                    main.finish_estimates(runtime_clock.now(), pipeline.take_estimate_events());
                }
                drop(motion_main);
                if let Some(writer) = motion_recording {
                    let reason = if result.is_ok() {
                        EndReason::Complete
                    } else {
                        EndReason::ReadError
                    };
                    let (notices, started) =
                        writer.finish_with_started(runtime_clock.now(), reason);
                    for notice in notices {
                        log.write(format_args!("{notice}"));
                    }
                    if started && !motion_console_announced && !desktop {
                        writeln!(console, "{}", super::motion::PRIVATE_MOTION_NOTICE)
                            .map_err(console_error)?;
                    }
                }
                finished_pipeline = Some(pipeline);
                result
            },
        );
        // Capture joins its reader before reporting a read error or removal.
        // Only that combined outcome can authorize the final session snapshot.
        if let Some(mut pipeline) = finished_pipeline {
            for notice in pipeline.finish_estimate_prior(result.is_ok()) {
                log.write(format_args!("{notice}"));
            }
        }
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
            return wait_for_desktop_quit(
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

    fn blocked_desktop_tick(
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
        publish_display(pairing, display.model(), tracking.pairing_view(), false);
        Ok(true)
    }

    fn wait_for_desktop_source(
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
            if !blocked_desktop_tick(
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

    fn wait_for_desktop_quit(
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
            if !blocked_desktop_tick(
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

    fn note_dongle_removed(display: &mut TrackingDisplay, at_ms: u64) {
        display.apply(
            at_ms,
            [openut_runtime::Output::Event(
                openut_core::event::Event::DongleRemoved,
            )],
        );
    }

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
                SetupOutput::SuppressSync(on) => {
                    super::suppress_setup_sync(pipeline, display, now_ms, on)
                }
                SetupOutput::Log(line) => log.write(format_args!("{line}")),
                SetupOutput::Send(_) | SetupOutput::ChangeHost(_) => {}
            }
        }
        if setup.flow().view().start_sent == StartSent::No {
            calibration.restore_unsent_setup(log);
        }
    }

    /// Notification images are written when the first notice needs them.
    struct LazyToast {
        icons: Option<PathBuf>,
        toast: Option<DesktopToast>,
    }

    impl NoticeSink for LazyToast {
        fn push(&mut self, notice: &Notice) -> io::Result<()> {
            self.toast
                .get_or_insert_with(|| {
                    DesktopToast::new(R5Config::default().wait_s, self.icons.as_deref())
                })
                .push(notice)
        }
    }

    fn deliver_notices(
        notify: &NotifyControl,
        display: &mut TrackingDisplay,
        tracking: &TrackerEvents,
        calibration: &mut CalibrationRuntime,
        toast: &mut LazyToast,
        log: &mut AppLog,
    ) {
        for notice in display.take_outlet_notices() {
            let tracker = display.notice_label(&notice, tracking);
            let (line, result) = super::battery_notice::deliver(
                &notice,
                tracker,
                notify.snapshot(),
                calibration.notice_sink(),
                toast,
            );
            log.write(format_args!("{line}"));
            if let Err(error) = result {
                log.write(format_args!("通知を出力できません（{}）。", error.kind()));
            }
        }
    }

    fn log_firmware_notices(
        notices: &mut crate::verified::FirmwareNotices,
        events: &[openut_runtime::Output],
        log: &mut AppLog,
    ) {
        for notice in notices.observe_events(events) {
            log_firmware_notice(notice, log);
        }
    }

    fn log_firmware_notice(notice: crate::verified::FirmwareNotice, log: &mut AppLog) {
        log.write(format_args!("{}", notice.message()));
    }

    fn make_tracker(config: K4Settings, physical: bool, features: FeatureSet) -> TrackerEvents {
        if physical {
            TrackerEvents::with_features(config.runtime, features)
        } else {
            TrackerEvents::with_config(config.runtime)
        }
    }

    fn open_transport(
        config: K4Settings,
        camera_rate: crate::hub_camera_rate::CameraRate,
        physical: bool,
        features: FeatureSet,
        devices: &DeviceList,
        current: openut_runtime::Current,
        runtime_clock: RuntimeClock,
    ) -> Result<K4Transport, String> {
        if physical {
            use crate::dongle_send::{SendGate, spawn_windows_worker};
            use openut_command::CameraRate;
            let endpoint = devices.dongle_path().map_err(|error| error.to_string())?;
            let gate = Arc::new(SendGate::with_features(current, features));
            let worker = spawn_windows_worker(Arc::clone(&gate), endpoint.to_owned(), move || {
                runtime_clock.mono_us()
            })
            .map_err(|_| "ドングルに接続できませんでした。".to_owned())?;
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
            ));
        }
        Ok(K4Transport::shadow(config.send_gap_ms, current, features))
    }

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

    fn publish_power(ui: &PowerUiRuntime, power: &PowerRuntime, display: &TrackingDisplay) {
        ui.publish(power_snapshot(power, display));
    }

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

        for line in transport.take_wake_logs() {
            log.write(format_args!("{line}"));
        }
    }

    struct HubMonitor(Sender<()>);

    impl HubMonitor {
        fn start(
            safety: Arc<SendSafety>,
            clock: RuntimeClock,
            interval_ms: u64,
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
                Ok(true) => Err(
                    "VIVE Hubが起動しています。VIVE Hubを終了してから、OpenUTを起動してください。"
                        .to_owned(),
                ),
                Err(_) => Err("VIVE Hub の動作を確認できませんでした。".to_owned()),
            }
        }
    }

    impl Drop for HubMonitor {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }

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

    fn create_console_stop(desktop: bool) -> Result<ConsoleStop, String> {
        ConsoleStop::for_desktop(desktop).map_err(|error| {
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
        _console: &mut impl Write,
        log: &mut AppLog,
    ) -> Result<(), String> {
        if let Some(writer) = recording {
            writer.capture(item, dropped_reports);
            for notice in writer.notices() {
                log.write(format_args!("{notice}"));
            }
        }
        Ok(())
    }

    fn close_recording(
        recording: Option<Recording>,
        at: Stamp,
        reason: EndReason,
        _console: &mut impl Write,
        log: &mut AppLog,
    ) -> Result<(), String> {
        if let Some(recording) = recording {
            for notice in recording.finish(at, reason) {
                log.write(format_args!("{notice}"));
            }
        }
        Ok(())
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
        #[cfg(test)]
        pub(crate) fn from_file(file: File) -> Self {
            Self(Some(file))
        }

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
        fn new(battery_low_percent: u8, notice_duration: Option<Duration>) -> Self {
            Self {
                display: TrackingDisplay::with_notices(
                    battery_low_percent,
                    notice_duration.map_or(0, |duration| duration.as_secs()),
                ),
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
                if let Some(estimate) = pipeline.estimate_counts() {
                    let _ = write!(line, " / {estimate}");
                }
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
    fn both_recordings_start_on_the_reader_and_steamvr_epoch_after_startup_delay() {
        use openut_dongle::run::Stamp;
        for delay in [0, 123_456, 12_345_678] {
            let at = recording_epoch(Stamp {
                mono_us: delay,
                wall_ms: 1_700_000_000_000 + (delay / 1_000) as i64,
            });
            assert_eq!(
                at,
                Stamp {
                    mono_us: 0,
                    wall_ms: 1_700_000_000_000
                }
            );
            // The shared writer's normalization therefore preserves a report's
            // original timestamp, rather than subtracting startup work twice.
            let report_us = delay + 8_000;
            assert_eq!(report_us.saturating_sub(at.mono_us), report_us);
        }
    }

    #[test]
    fn startup_settings_report_explicit_local_angular_velocity_on_one_line() {
        let line = effective_settings_line(
            RunConfig {
                bridge: BridgeSettings {
                    angular_velocity: AngularVelocity::Local,
                    ..BridgeSettings::default()
                },
                ..RunConfig::default()
            },
            FeatureSet::none(),
            CameraRate::Hz60,
            true,
        );
        assert_eq!(
            line,
            "起動時の設定　send_velocity=true angular_velocity=local extra_prediction_ms=0 identify_wait_ms=10000 features=なし camera_fps=60 Hz wake=true body_rotation=+x-y-z body_origin=vive_hub"
        );
        assert_eq!(line.lines().count(), 1);
    }

    #[test]
    fn startup_settings_report_explicit_body_settings() {
        let config =
            RunConfig::parse("[space]\nbody_rotation='+x+y+z'\nbody_origin='dongle'").unwrap();
        let line = effective_settings_line(config, FeatureSet::none(), CameraRate::Hz60, true);
        assert!(line.ends_with("body_rotation=+x+y+z body_origin=dongle"));
        assert_eq!(line.lines().count(), 1);
    }

    #[test]
    fn startup_settings_report_the_resolved_values_on_one_line() {
        let bridge = BridgeSettings {
            send_velocity: true,
            angular_velocity: AngularVelocity::Body,
            extra_prediction_ms: 37,
            identify_wait_ms: 12_000,
        };
        for (features, name) in [
            (FeatureSet::none(), "なし".to_owned()),
            (
                FeatureSet::all(),
                "トラッキング、ペアリング、セットアップ、電源の操作、ホストへの問い合わせ"
                    .to_owned(),
            ),
        ] {
            for rate in [CameraRate::Hz50, CameraRate::Hz60] {
                let line = effective_settings_line(
                    RunConfig {
                        bridge,
                        ..RunConfig::default()
                    },
                    features,
                    rate,
                    true,
                );
                assert_eq!(
                    line,
                    format!(
                        "起動時の設定　send_velocity=true angular_velocity=body extra_prediction_ms=37 identify_wait_ms=12000 features={name} camera_fps={} Hz wake=true body_rotation=+x-y-z body_origin=vive_hub",
                        rate.fps()
                    )
                );
                assert_eq!(line.lines().count(), 1);
            }
        }
        assert_eq!(
            effective_settings_line(
                RunConfig::default(),
                FeatureSet::none(),
                CameraRate::Hz60,
                false
            ),
            "起動時の設定　send_velocity=true angular_velocity=local extra_prediction_ms=0 identify_wait_ms=10000 features=なし camera_fps=60 Hz wake=false body_rotation=+x-y-z body_origin=vive_hub"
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
                effective_settings_line(config, FeatureSet::none(), CameraRate::Hz60, false),
                format!(
                    "起動時の設定　send_velocity={enabled} angular_velocity=local extra_prediction_ms=0 identify_wait_ms=10000 features=なし camera_fps=60 Hz wake=false body_rotation=+x-y-z body_origin=vive_hub"
                )
            );
        }
        let invalid = RunConfig::parse("[bridge]\nsend_velocity = 'invalid'\n").unwrap();
        assert_eq!(invalid.bridge, defaults.bridge);
        assert_eq!(
            effective_settings_line(invalid, FeatureSet::none(), CameraRate::Hz60, false),
            effective_settings_line(defaults, FeatureSet::none(), CameraRate::Hz60, false)
        );
        let (invalid, warning) =
            RunConfig::parse_with_warning("[bridge]\nangular_velocity = 'invalid'\n").unwrap();
        assert_eq!(warning, Some(crate::config::ConfigWarning::BridgeMotion));
        assert_eq!(
            effective_settings_line(invalid, FeatureSet::none(), CameraRate::Hz60, false),
            effective_settings_line(defaults, FeatureSet::none(), CameraRate::Hz60, false)
        );
        for mode in ["off", "body", "local"] {
            let explicit =
                RunConfig::parse(&format!("[bridge]\nangular_velocity = '{mode}'\n")).unwrap();
            assert_eq!(
                effective_settings_line(explicit, FeatureSet::none(), CameraRate::Hz60, false),
                format!(
                    "起動時の設定　send_velocity=true angular_velocity={mode} extra_prediction_ms=0 identify_wait_ms=10000 features=なし camera_fps=60 Hz wake=false body_rotation=+x-y-z body_origin=vive_hub"
                )
            );
        }
    }
}
