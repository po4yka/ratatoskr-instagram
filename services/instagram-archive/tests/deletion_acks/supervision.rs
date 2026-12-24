//! The consumer and the repeats under the supervisor: what makes the service unready and what does
//! not.

use super::*;

/// Waits until the supervised task `name` has `wanted` state.
async fn wait_for_task(runtime: &RuntimeState, name: &str, wanted: ComponentState) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let components = runtime.tasks().components();
        if components.contains(&(name.to_owned(), wanted)) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{name} never became {wanted:?}: {components:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_durable_with_another_ack_wait_keeps_the_service_unready() {
    let _serial = ONE_AT_A_TIME.lock().await;
    let test = TestDatabase::create().await.expect("a disposable database");
    for (ack_wait, wanted) in [
        (30, ComponentState::Ready),
        (10, ComponentState::Down("restarting")),
    ] {
        let broker = StanzaBroker::start();
        let (_edge, client) = private_bus(&broker, Duration::from_secs(ack_wait)).await;
        let runtime = RuntimeState::new();
        runtime.mark_startup_complete();
        let mut supervisor = Supervisor::new(runtime.tasks().clone(), CancellationToken::new());
        supervisor.spawn_consumer(
            client,
            acks_consumer(),
            acks_processor(&test.database).expect("the processor"),
        );
        wait_for_task(&runtime, ACKS_DURABLE, wanted).await;
        assert_eq!(runtime.is_ready(), wanted == ComponentState::Ready);
        supervisor
            .drain(Duration::from_secs(10))
            .await
            .expect("the consumer stops cleanly");
    }
    test.cleanup().await.expect("cleanup drops the database");
}

#[tokio::test]
async fn readiness_stays_green_while_knowledge_never_answers() {
    let _serial = ONE_AT_A_TIME.lock().await;
    let broker = StanzaBroker::start();
    let (edge, client) = private_bus(&broker, Duration::from_secs(30)).await;
    let test = TestDatabase::create().await.expect("a disposable database");
    let id = removal_of(&test.database, owner_uuid()).await;
    let runtime = RuntimeState::new();
    runtime.mark_startup_complete();
    let mut supervisor = Supervisor::new(runtime.tasks().clone(), CancellationToken::new());
    let publisher = PublisherConfig {
        poll_interval_ms: 50,
        ..PublisherConfig::default()
    };
    supervisor.spawn_relay(relay(&test.database, client, &publisher).expect("the relay"));
    tasks::keep_outbox(
        &mut supervisor,
        test.database.clone(),
        ResendPolicy::new(Duration::from_millis(400), Duration::from_millis(800)),
        Duration::from_millis(50),
    );

    tokio::time::sleep(Duration::from_secs(3)).await;

    let (acknowledged, _, resends) = row_state(&test.database, id).await;
    assert!(!acknowledged, "Knowledge never answered");
    assert!(
        resends >= 2,
        "the removal keeps being published again, the wait doubling to the cap: {resends}"
    );
    assert!(
        runtime.is_ready(),
        "a Knowledge outage never makes the service unready: {:?}",
        runtime.checks()
    );
    let stream = edge
        .get_stream(ACKS_STREAM)
        .await
        .expect("the events stream is readable");
    let copies: Vec<_> = stored_copies(&stream, 3).await;
    assert!(
        copies.iter().all(|copy| copy.0 == id.to_string()),
        "every copy carries the same Nats-Msg-Id"
    );
    supervisor
        .drain(Duration::from_secs(10))
        .await
        .expect("the tasks stop cleanly");
    test.cleanup().await.expect("cleanup drops the database");
}
