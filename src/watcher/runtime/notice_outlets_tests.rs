use std::time::Instant;

use openut_core::rules::RuleId;
use openut_space::fingerprint::SpaceFingerprint;

use super::*;
use crate::paths::TestDirectory;
use crate::steamvr::client::{Backend, OverlayCommand, OverlayResult, SteamVrEvent, TrackedPose};

const START: LogTime = LogTime(1_795_824_000_000);

struct FakeSteamVr(Arc<AtomicBool>);

impl Backend for FakeSteamVr {
    fn connect(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn disconnect(&mut self) {}

    fn poll_event(&mut self) -> Option<SteamVrEvent> {
        self.0
            .swap(false, Ordering::Relaxed)
            .then_some(SteamVrEvent::Quit)
    }

    fn raw_poses(&mut self) -> Vec<TrackedPose> {
        Vec::new()
    }

    fn fingerprint(&mut self) -> Option<SpaceFingerprint> {
        None
    }

    fn overlay(&mut self, _command: OverlayCommand) -> OverlayResult {
        Err("acceptance test captures notices at the outlet".to_owned())
    }
}

#[derive(Default)]
struct RecordingSink(Vec<(RuleId, Option<u8>)>);

impl NoticeSink for RecordingSink {
    fn push(&mut self, notice: &Notice) -> io::Result<()> {
        self.0.push((notice.rule, notice.battery_percent));
        Ok(())
    }
}

struct Fixture {
    _scratch: TestDirectory,
    input_file: PathBuf,
    source: FsLogSource,
    client: Client,
    quit: Arc<AtomicBool>,
    watcher: Watcher,
    config: NotifyConfig,
    console: RecordingSink,
    desktop: RecordingSink,
    overlay: RecordingSink,
    previous_line: Option<&'static str>,
    log: AppLog,
}

impl Fixture {
    fn new(steamvr_enabled: bool) -> Self {
        let scratch = TestDirectory::new().unwrap();
        let input_file = scratch.0.join("ViveTrackerServer_20261128.txt");
        let source = FsLogSource::new(scratch.0.clone());
        let (config, _) = WatchConfig::parse(&format!(
            "[watch]\nlateness_ms = 0\n[notify]\nsteamvr = {steamvr_enabled}\ndesktop = true"
        ))
        .unwrap();
        let quit = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&quit);
        let client = Client::start(Instant::now(), move || FakeSteamVr(signal)).unwrap();
        let notify = config.notify;
        let mut fixture = Self {
            _scratch: scratch,
            input_file,
            source,
            client,
            quit,
            watcher: Watcher::new(config),
            config: notify,
            console: RecordingSink::default(),
            desktop: RecordingSink::default(),
            overlay: RecordingSink::default(),
            previous_line: None,
            log: AppLog::new(None, START),
        };
        fixture.wait_for_connection(true);
        fixture.append(0, "Tracker Server Starts.");
        fixture.append(500, "Add new tracker: (1), connection type: 1");
        fixture.append(1_000, "Add new tracker: (2), connection type: 1");
        fixture.battery(2_000, 42);
        assert!(!fixture.poll(3_000));
        assert!(fixture.console.0.is_empty());
        fixture
    }

    fn disconnect(&self) {
        self.quit.store(true, Ordering::Relaxed);
        self.wait_for_connection(false);
    }

    fn wait_for_connection(&self, connected: bool) {
        let started = Instant::now();
        while self.client.state().connected != connected {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "fake SteamVR did not transition to connected={connected}"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn append(&self, millis: i64, message: &str) {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.input_file)
            .unwrap();
        writeln!(
            file,
            "[{} +0 0x1 INFO Test] [1] {message}",
            LogTime(START.0 + millis)
        )
        .unwrap();
    }

    fn battery(&self, millis: i64, percent: u8) {
        self.append(
            millis,
            &format!("display index: 1, device index: 2, connected: 1, charging: 0, percentage: {percent}, map status: 6, map state: 2, is host: 0, bIsConnectedOnUSB: 0"),
        );
    }

    fn poll(&mut self, millis: i64) -> bool {
        let now = LogTime(START.0 + millis);
        let mut outlets = NoticeOutlets {
            config: self.config,
            client: Some(&self.client),
            console: &mut self.console,
            desktop: Some(&mut self.desktop),
            overlay: Some(&mut self.overlay),
        };
        let round = outlets.poll(&mut self.watcher, &self.source, now, None, None);
        let catching_up = round.catching_up;
        report(
            round,
            now,
            None,
            &mut outlets,
            &mut self.previous_line,
            &mut self.log,
        );
        catching_up
    }
}

#[test]
fn disabled_vr_outlet_drops_battery_without_affecting_desktop_r1() {
    let mut fixture = Fixture::new(false);
    fixture.battery(4_000, 19);
    for at in [5_000, 13_000, 21_000] {
        fixture.append(at, "Wifi info is not yet available.");
    }
    fixture.poll(21_000);

    assert_eq!(
        fixture.console.0,
        [(RuleId::B1, Some(19)), (RuleId::R1, None)]
    );
    assert_eq!(fixture.desktop.0, [(RuleId::R1, None)]);
    assert!(fixture.overlay.0.is_empty());
}

#[test]
fn steamvr_quit_routes_next_battery_notice_to_desktop() {
    let mut fixture = Fixture::new(true);
    fixture.battery(4_000, 19);
    fixture.poll(4_000);
    assert_eq!(fixture.overlay.0, [(RuleId::B1, Some(19))]);
    assert!(fixture.desktop.0.is_empty());

    fixture.disconnect();
    fixture.battery(5_000, 42);
    fixture.battery(16_000, 18);
    fixture.poll(16_000);

    assert_eq!(
        fixture.console.0,
        [(RuleId::B1, Some(19)), (RuleId::B1, Some(18))]
    );
    assert_eq!(fixture.overlay.0, [(RuleId::B1, Some(19))]);
    assert_eq!(fixture.desktop.0, [(RuleId::B1, Some(18))]);
}
