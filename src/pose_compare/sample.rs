//! Read-only sampling and privacy-preserving device discovery.

use std::time::Instant;

use openut_space::{Quat, Vec3};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Driver {
    OpenUt,
    Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Device {
    pub index: u32,
    pub driver: Driver,
    pub name_number: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DevicePose {
    pub device: u32,
    pub connected: bool,
    pub valid: bool,
    pub result: i64,
    pub position: Vec3,
    pub rotation: Quat,
    pub velocity: Vec3,
    pub angular_velocity: Vec3,
}

impl DevicePose {
    pub fn unavailable(device: u32) -> Self {
        Self {
            device,
            connected: false,
            valid: false,
            result: 0,
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            velocity: Vec3::ZERO,
            angular_velocity: Vec3::ZERO,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayTiming {
    pub frequency_hz: f64,
    pub seconds_to_photons: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Row {
    pub t_us: u64,
    pub frame: Option<u64>,
    pub h_s: Option<f64>,
    pub device: Device,
    pub now: DevicePose,
    pub predicted: Option<DevicePose>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Capture {
    pub seconds: u32,
    pub reads: u64,
    pub long_gaps: u64,
    pub display: Option<DisplayTiming>,
    /// One horizon per successful read, including reads with no tracker devices.
    pub horizons_s: Vec<f64>,
    pub rows: Vec<Row>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum StringProperty {
    TrackingSystemName = 1000,
    SerialNumber = 1002,
}

/// Only discovery uses strings; captured records retain numeric names and a category.
pub trait DeviceProperties {
    fn is_tracker(&mut self, device: u32) -> bool;
    fn string_property(&mut self, device: u32, property: StringProperty) -> Option<String>;
}

pub fn discover_devices(properties: &mut impl DeviceProperties, device_count: u32) -> Vec<Device> {
    let mut devices = Vec::new();
    for index in 0..device_count {
        if !properties.is_tracker(index) {
            continue;
        }
        let driver = if properties
            .string_property(index, StringProperty::TrackingSystemName)
            .as_deref()
            == Some("openut")
        {
            Driver::OpenUt
        } else {
            Driver::Other
        };
        let name_number = (driver == Driver::OpenUt)
            .then(|| properties.string_property(index, StringProperty::SerialNumber))
            .flatten()
            .and_then(|serial| {
                let number = serial.strip_prefix("OpenUT-tracker-")?;
                (!number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()))
                    .then(|| number.parse().ok())
                    .flatten()
            });
        devices.push(Device {
            index,
            driver,
            name_number,
        });
    }
    devices
}

pub trait Backend {
    fn display_timing(&mut self) -> Option<DisplayTiming>;
    fn tracker_devices(&mut self) -> Vec<Device>;
    fn vsync(&mut self) -> Option<(f64, u64)>;
    fn poses(&mut self, prediction_s: f32) -> Vec<DevicePose>;
}

pub trait Clock {
    fn elapsed_us(&self) -> u64;
    fn wait_until(&mut self, at_us: u64);
}

pub struct RealtimeClock(Instant);

impl Default for RealtimeClock {
    fn default() -> Self {
        Self(Instant::now())
    }
}

impl Clock for RealtimeClock {
    fn elapsed_us(&self) -> u64 {
        u64::try_from(self.0.elapsed().as_micros()).unwrap_or(u64::MAX)
    }

    fn wait_until(&mut self, at_us: u64) {
        while self.elapsed_us() < at_us {
            std::thread::yield_now();
        }
    }
}

pub fn prediction_horizon(display: Option<DisplayTiming>, since_vsync_s: f64) -> Option<f64> {
    let timing = display?;
    if !timing.frequency_hz.is_finite()
        || timing.frequency_hz <= 0.0
        || !timing.seconds_to_photons.is_finite()
        || timing.seconds_to_photons < 0.0
        || !since_vsync_s.is_finite()
        || since_vsync_s < 0.0
    {
        return None;
    }
    let horizon = timing.frequency_hz.recip() - since_vsync_s + timing.seconds_to_photons;
    (0.0..=0.2).contains(&horizon).then_some(horizon)
}

/// The backend has no command, event-polling, overlay or dongle methods.
pub fn collect(backend: &mut impl Backend, seconds: u32, clock: &mut impl Clock) -> Capture {
    let display = backend.display_timing();
    let mut capture = Capture {
        seconds,
        reads: 0,
        long_gaps: 0,
        display,
        horizons_s: Vec::new(),
        rows: Vec::new(),
    };
    let until = u64::from(seconds) * 1_000_000;
    let mut next = 0;
    let mut next_discovery = 0;
    let mut devices = Vec::new();
    let mut previous: Option<u64> = None;
    loop {
        clock.wait_until(next);
        let now_us = clock.elapsed_us();
        if now_us >= until {
            break;
        }
        if previous.is_some_and(|at| now_us.saturating_sub(at) > 10_000) {
            capture.long_gaps += 1;
        }
        previous = Some(now_us);
        if now_us >= next_discovery {
            devices = backend.tracker_devices();
            next_discovery = now_us.saturating_add(1_000_000);
        }
        let vsync = backend.vsync();
        let h_s = vsync.and_then(|(since, _)| prediction_horizon(display, since));
        if let Some(h) = h_s {
            capture.horizons_s.push(h);
        }
        let current = backend.poses(0.0);
        let predicted = h_s.map(|h| backend.poses(h as f32));
        for &device in &devices {
            capture.rows.push(Row {
                t_us: now_us,
                frame: vsync.map(|(_, frame)| frame),
                h_s,
                device,
                now: current
                    .iter()
                    .find(|pose| pose.device == device.index)
                    .copied()
                    .unwrap_or_else(|| DevicePose::unavailable(device.index)),
                predicted: predicted
                    .as_ref()
                    .and_then(|poses| poses.iter().find(|pose| pose.device == device.index))
                    .copied(),
            });
        }
        capture.reads += 1;
        next = now_us.saturating_add(2_000);
    }
    capture
}
