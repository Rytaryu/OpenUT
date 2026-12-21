use super::*;

fn fingerprint(universe: u64) -> Option<SpaceFingerprint> {
    SpaceFingerprint::new(universe, POSE, None)
}

#[test]
fn rereads_once_at_the_connection_deadline_even_when_the_value_is_unchanged() {
    let origin = Instant::now();
    let (client, outbox, _requests) = detached_client();
    let mut worker = Worker::new(
        MockBackend {
            fingerprint: fingerprint(1),
            dashboard_hidden: true,
            ..Default::default()
        },
        origin,
        origin,
    );
    poll(&mut worker, origin, &client.control, &outbox);
    let (state, observations) = client.space_observations();
    assert!(!state.space_settled);
    assert_eq!(state.since_connection, Some(Duration::ZERO));
    assert_eq!(
        observations,
        [SpaceObservation {
            fingerprint: fingerprint(1),
            cause: SpaceChangeCause::Connection,
            since_connection: Duration::ZERO,
            settled: false,
            connection_epoch: 1,
        }]
    );

    let before = SPACE_SETTLE_INTERVAL - Duration::from_nanos(1);
    poll(&mut worker, origin + before, &client.control, &outbox);
    assert_eq!(worker.backend.fingerprint_reads, 1);
    assert!(!client.state().space_settled);
    assert_eq!(client.state().since_connection, Some(before));
    // The event schedule shifted to 10.5 seconds, but settling has its own deadline.
    assert_eq!(worker.wait(origin + before, None), Duration::from_nanos(1));

    poll(
        &mut worker,
        origin + SPACE_SETTLE_INTERVAL,
        &client.control,
        &outbox,
    );
    assert_eq!(worker.backend.fingerprint_reads, 2);
    let (state, observations) = client.space_observations();
    assert!(state.space_settled);
    assert_eq!(state.fingerprint_cause, SpaceChangeCause::ConnectionSettled);
    assert_eq!(
        observations,
        [SpaceObservation {
            fingerprint: fingerprint(1),
            cause: SpaceChangeCause::ConnectionSettled,
            since_connection: SPACE_SETTLE_INTERVAL,
            settled: true,
            connection_epoch: 1,
        }]
    );
    assert_eq!(
        client
            .events()
            .filter(|event| matches!(event, ClientEvent::Fingerprint(_)))
            .count(),
        2
    );
    for seconds in [11, 20, 30] {
        poll(
            &mut worker,
            origin + Duration::from_secs(seconds),
            &client.control,
            &outbox,
        );
    }
    assert_eq!(worker.backend.fingerprint_reads, 2);
    assert!(client.space_observations().1.is_empty());
}

#[test]
fn connection_age_starts_after_success_and_failed_attempts_do_not_start_settling() {
    let origin = Instant::now();
    let (client, outbox, _requests) = detached_client();
    let mut worker = Worker::new(
        MockBackend {
            failures: 1,
            fingerprint: fingerprint(1),
            dashboard_hidden: true,
            ..Default::default()
        },
        origin,
        origin,
    );
    poll(&mut worker, origin, &client.control, &outbox);
    assert_eq!(worker.backend.fingerprint_reads, 0);
    assert_eq!(client.state(), ClientState::default());
    assert!(client.space_observations().1.is_empty());

    let attempt_at = origin + RECONNECT_INTERVAL;
    let connected_at = attempt_at + Duration::from_secs(4);
    worker.poll(attempt_at, || connected_at, &client.control, &outbox);
    let (state, observations) = client.space_observations();
    assert_eq!(state.connection_epoch, 1);
    assert_eq!(state.since_connection, Some(Duration::ZERO));
    assert_eq!(observations[0].since_connection, Duration::ZERO);
    poll(
        &mut worker,
        connected_at + SPACE_SETTLE_INTERVAL - Duration::from_nanos(1),
        &client.control,
        &outbox,
    );
    assert_eq!(worker.backend.fingerprint_reads, 1);
    poll(
        &mut worker,
        connected_at + SPACE_SETTLE_INTERVAL,
        &client.control,
        &outbox,
    );
    assert_eq!(worker.backend.fingerprint_reads, 2);
    assert!(client.state().space_settled);
}

#[test]
fn quitting_during_the_wait_or_at_its_deadline_cancels_it_and_reconnect_restarts_it() {
    for quit_after in [Duration::from_secs(4), SPACE_SETTLE_INTERVAL] {
        let origin = Instant::now();
        let (client, outbox, _requests) = detached_client();
        let mut worker = Worker::new(
            MockBackend {
                fingerprint: fingerprint(1),
                dashboard_hidden: true,
                ..Default::default()
            },
            origin,
            origin,
        );
        poll(&mut worker, origin, &client.control, &outbox);
        worker.backend.pending.push_back(SteamVrEvent::Quit);
        let quit_at = origin + quit_after;
        poll(&mut worker, quit_at, &client.control, &outbox);
        assert_eq!(worker.backend.fingerprint_reads, 1);
        assert!(!client.state().connected);
        assert!(!client.state().space_settled);
        assert_eq!(client.state().since_connection, None);

        let reconnect_at = quit_at + RECONNECT_INTERVAL;
        poll(&mut worker, reconnect_at, &client.control, &outbox);
        assert_eq!(worker.backend.fingerprint_reads, 2);
        assert_eq!(client.state().connection_epoch, 2);
        assert!(!client.state().space_settled);
        poll(
            &mut worker,
            reconnect_at + SPACE_SETTLE_INTERVAL - Duration::from_nanos(1),
            &client.control,
            &outbox,
        );
        assert_eq!(worker.backend.fingerprint_reads, 2);
        poll(
            &mut worker,
            reconnect_at + SPACE_SETTLE_INTERVAL,
            &client.control,
            &outbox,
        );
        assert_eq!(worker.backend.fingerprint_reads, 3);
        let (state, observations) = client.space_observations();
        assert!(state.space_settled);
        assert_eq!(
            observations
                .iter()
                .map(|observation| (observation.connection_epoch, observation.cause))
                .collect::<Vec<_>>(),
            [
                (1, SpaceChangeCause::Connection),
                (2, SpaceChangeCause::Connection),
                (2, SpaceChangeCause::ConnectionSettled),
            ]
        );
        assert_eq!(observations[1].since_connection, Duration::ZERO);
        assert_eq!(observations[2].since_connection, SPACE_SETTLE_INTERVAL);
    }
}

#[test]
fn all_event_reads_keep_their_own_values_and_causes_when_notifications_are_full() {
    let origin = Instant::now();
    let (client, outbox, _requests) = detached_client_with_capacity(1);
    let mut worker = Worker::new(
        MockBackend {
            fingerprint: fingerprint(1),
            dashboard_hidden: true,
            ..Default::default()
        },
        origin,
        origin,
    );
    poll(&mut worker, origin, &client.control, &outbox);
    let causes = [
        SpaceChangeCause::ChaperoneUniverseHasChanged,
        SpaceChangeCause::ChaperoneRoomSetupCommitted,
        SpaceChangeCause::ChaperoneRoomSetupCommitted,
        SpaceChangeCause::StandingZeroPoseReset,
    ];
    worker.backend.fingerprint_script = [
        fingerprint(2),
        fingerprint(2),
        fingerprint(2),
        fingerprint(3),
    ]
    .into();
    worker
        .backend
        .pending
        .extend(causes.into_iter().map(SteamVrEvent::SpaceChangedBy));
    poll(
        &mut worker,
        origin + EVENT_INTERVAL,
        &client.control,
        &outbox,
    );
    let (state, observations) = client.space_observations();
    assert_eq!(worker.backend.fingerprint_reads, 5);
    assert_eq!(observations.len(), 5);
    assert_eq!(state.fingerprint, fingerprint(3));
    for (index, cause) in causes.into_iter().enumerate() {
        let observation = observations[index + 1];
        assert_eq!(observation.cause, cause);
        assert_eq!(observation.since_connection, EVENT_INTERVAL);
        assert!(!observation.settled);
        assert_eq!(observation.connection_epoch, 1);
        assert_eq!(
            observation.fingerprint,
            fingerprint(if index == 3 { 3 } else { 2 })
        );
    }
    assert_eq!(
        client.events().collect::<Vec<_>>(),
        [ClientEvent::Connected]
    );
    assert!(client.space_observations().1.is_empty());

    poll(
        &mut worker,
        origin + SPACE_SETTLE_INTERVAL,
        &client.control,
        &outbox,
    );
    client.space_observations();
    worker.backend.fingerprint = fingerprint(4);
    worker
        .backend
        .pending
        .push_back(SteamVrEvent::SpaceChangedBy(
            SpaceChangeCause::StandingZeroPoseReset,
        ));
    let at = SPACE_SETTLE_INTERVAL + EVENT_INTERVAL;
    poll(&mut worker, origin + at, &client.control, &outbox);
    let (_, observations) = client.space_observations();
    assert_eq!(observations.len(), 1);
    assert_eq!(observations[0].fingerprint, fingerprint(4));
    assert_eq!(
        observations[0].cause,
        SpaceChangeCause::StandingZeroPoseReset
    );
    assert!(observations[0].settled);
    assert_eq!(observations[0].since_connection, at);
}

#[test]
fn missing_reads_are_observed_and_the_deadline_does_not_read_twice() {
    let origin = Instant::now();
    let (client, outbox, _requests) = detached_client();
    let mut worker = Worker::new(
        MockBackend {
            dashboard_hidden: true,
            ..Default::default()
        },
        origin,
        origin,
    );
    poll(&mut worker, origin, &client.control, &outbox);
    poll(
        &mut worker,
        origin + EVENT_INTERVAL,
        &client.control,
        &outbox,
    );
    assert_eq!(worker.backend.fingerprint_reads, 2);
    assert_eq!(client.space_observations().1.len(), 2);
    poll(
        &mut worker,
        origin + SPACE_SETTLE_INTERVAL,
        &client.control,
        &outbox,
    );
    assert_eq!(worker.backend.fingerprint_reads, 3);
    let (state, observations) = client.space_observations();
    assert!(state.space_settled);
    assert_eq!(observations.len(), 1);
    assert_eq!(observations[0].fingerprint, None);
    assert_eq!(observations[0].cause, SpaceChangeCause::ConnectionSettled);
    assert!(observations[0].settled);
    worker.backend.fingerprint = fingerprint(1);
    poll(
        &mut worker,
        origin + SPACE_SETTLE_INTERVAL + EVENT_INTERVAL,
        &client.control,
        &outbox,
    );
    let (_, observations) = client.space_observations();
    assert_eq!(observations.len(), 1);
    assert_eq!(observations[0].fingerprint, fingerprint(1));
    assert_eq!(observations[0].cause, SpaceChangeCause::Connection);
    assert!(observations[0].settled);
}

#[test]
fn observation_queue_is_bounded_and_retains_the_latest_reads() {
    let origin = Instant::now();
    let (client, outbox, _requests) = detached_client_with_capacity(1);
    let mut worker = Worker::new(
        MockBackend {
            fingerprint: fingerprint(1),
            dashboard_hidden: true,
            ..Default::default()
        },
        origin,
        origin,
    );
    poll(&mut worker, origin, &client.control, &outbox);
    worker.backend.pending.extend(std::iter::repeat_n(
        SteamVrEvent::SpaceChanged,
        SPACE_OBSERVATION_CAPACITY,
    ));
    poll(
        &mut worker,
        origin + EVENT_INTERVAL,
        &client.control,
        &outbox,
    );
    let (_, observations) = client.space_observations();
    assert_eq!(observations.len(), SPACE_OBSERVATION_CAPACITY);
    assert_eq!(
        worker.backend.fingerprint_reads,
        SPACE_OBSERVATION_CAPACITY + 1
    );
    assert!(observations.iter().all(|observation| {
        observation.cause == SpaceChangeCause::UnknownEvent
            && observation.since_connection == EVENT_INTERVAL
    }));
    assert!(client.space_observations().1.is_empty());
}
