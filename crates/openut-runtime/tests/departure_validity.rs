//! DC-03p carries the noticed generation across its cut, never across a reconnect.

use openut_dongle::record::TrackerLabel;
use openut_runtime::{Config, DropReason, Input, Runtime, Slot, Target, Validity};

#[test]
fn a_departure_permission_survives_its_cut_but_not_a_new_connection_and_cut() {
    let slot = Slot::new(4).unwrap();
    let target = Target {
        slot,
        label: TrackerLabel('E'),
    };
    let mut runtime: Runtime = Runtime::new(Config::default());
    runtime.start(0);
    runtime.apply(1, Input::Connected(target));
    let conn = runtime.current().connections[slot.index()].unwrap();
    let permission = Validity::DepartureSlot { conn };
    assert_eq!(
        permission.check(target, &runtime.current()),
        Err(DropReason::Departing)
    );
    runtime.apply(2, Input::PowerOff(slot));
    assert_eq!(permission.check(target, &runtime.current()), Ok(()));
    runtime.apply(10, Input::Disconnected(slot));
    assert_eq!(
        runtime.current().latest_connections[slot.index()],
        Some(conn)
    );
    assert_eq!(permission.check(target, &runtime.current()), Ok(()));
    runtime.apply(11, Input::Connected(target));
    assert_eq!(
        permission.check(target, &runtime.current()),
        Err(DropReason::Disconnected)
    );
    runtime.apply(12, Input::Disconnected(slot));
    assert_eq!(
        permission.check(target, &runtime.current()),
        Err(DropReason::Disconnected)
    );
}

#[test]
fn adopting_an_attached_connection_also_replaces_the_latest_generation() {
    let slot = Slot::new(2).unwrap();
    let target = Target {
        slot,
        label: TrackerLabel('C'),
    };
    let mut runtime: Runtime = Runtime::new(Config::default());
    runtime.start(0);
    runtime.apply(1, Input::Connected(target));
    let old = runtime.current().connections[slot.index()].unwrap();
    runtime.apply(2, Input::PowerOff(slot));
    runtime.apply(3, Input::Disconnected(slot));
    // A report before a connected notice adopts a fresh attached generation.
    runtime.apply(4, Input::Attached(target));
    let current = runtime.current();
    assert_ne!(current.latest_connections[slot.index()], Some(old));
    assert_eq!(
        current.latest_connections[slot.index()],
        current.connections[slot.index()]
    );
    assert_eq!(
        Validity::DepartureSlot { conn: old }.check(target, &current),
        Err(DropReason::Disconnected)
    );
}
