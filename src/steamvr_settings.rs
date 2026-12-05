//! Read and update just the VIVE Hub driver's enable setting (K2-7).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

mod storage;

pub use storage::{HubDriver, HubDriverError, HubToggle};

/// The user-facing enable state, independent of SteamVR's process state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HubDriverState {
    Absent,
    Enabled,
    Disabled,
}

/// Ask at each integrated startup, unless the user opted out or Hub is inactive.
pub fn should_ask_hub_off(state: HubDriverState, ask_hub_off: bool) -> bool {
    ask_hub_off && state == HubDriverState::Enabled
}

const SETTINGS_FILE: &str = "steamvr.vrsettings";
const HUB_DRIVER: &str = "vive_ultimate_tracker";
const HUB_SECTION: &str = "driver_vive_ultimate_tracker";
const ENABLE: &str = "enable";
const RECORD_SCHEMA: u8 = 2;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Original {
    NoSection,
    NoEnable,
    Enabled,
    Disabled,
}

impl Original {
    fn enable_text(self) -> &'static str {
        match self {
            Self::NoSection | Self::NoEnable => "なし",
            Self::Enabled => "true",
            Self::Disabled => "false",
        }
    }
}

#[derive(Deserialize, Eq, PartialEq, Serialize)]
struct RestoreRecord {
    schema: u8,
    before: Original,
    destination: Option<PathBuf>,
}

impl RestoreRecord {
    fn new(before: Original, destination: &Path) -> Self {
        Self {
            schema: RECORD_SCHEMA,
            before,
            destination: Some(destination.to_owned()),
        }
    }

    fn read(bytes: &[u8]) -> Option<Self> {
        let record: Self = serde_json::from_slice(bytes).ok()?;
        match (record.schema, record.destination.as_deref()) {
            (1, None) => Some(record),
            (RECORD_SCHEMA, Some(destination)) if destination.is_absolute() => Some(record),
            _ => None,
        }
    }
}

fn settings_path(registry: &Value) -> Option<PathBuf> {
    let first = registry.get("config")?.as_array()?.first()?.as_str()?;
    let directory = Path::new(first);
    (directory.is_absolute() && !first.contains('\0')).then(|| directory.join(SETTINGS_FILE))
}

fn driver_state(settings: &Map<String, Value>) -> Option<Original> {
    let Some(section) = settings.get(HUB_SECTION) else {
        return Some(Original::NoSection);
    };
    match section.as_object()?.get(ENABLE) {
        None => Some(Original::NoEnable),
        Some(Value::Bool(true)) => Some(Original::Enabled),
        Some(Value::Bool(false)) => Some(Original::Disabled),
        Some(_) => None,
    }
}

fn set_enable(settings: &mut Map<String, Value>, enabled: bool) {
    let section = settings
        .entry(HUB_SECTION)
        .or_insert_with(|| Value::Object(Map::new()));
    if let Some(section) = section.as_object_mut() {
        section.insert(ENABLE.into(), Value::Bool(enabled));
    }
}

fn restore_enable(
    settings: &mut Map<String, Value>,
    current: Original,
    original: Option<Original>,
) {
    match original {
        Some(original @ (Original::NoSection | Original::NoEnable)) => {
            if let Some(section) = settings.get_mut(HUB_SECTION).and_then(Value::as_object_mut) {
                section.remove(ENABLE);
                if original == Original::NoSection && section.is_empty() {
                    settings.remove(HUB_SECTION);
                }
            }
        }
        Some(Original::Enabled) => set_enable(settings, true),
        Some(Original::Disabled) | None if current == Original::Disabled => {
            set_enable(settings, true);
        }
        Some(Original::Disabled) | None => {}
    }
}

fn is_hub_driver(path: &str) -> bool {
    path.trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .is_some_and(|directory| directory.eq_ignore_ascii_case(HUB_DRIVER))
}

fn is_openut_driver(path: &str, driver: &Path) -> bool {
    driver.to_str().is_some_and(|driver| {
        let path = path.replace('\\', "/");
        let driver = driver.replace('\\', "/");
        path.trim_end_matches('/')
            .eq_ignore_ascii_case(driver.trim_end_matches('/'))
    })
}
