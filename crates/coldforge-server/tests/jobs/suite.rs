// Included by `jobs.rs` once for each database, after its `Pool` and `database()`.

/// The database of one test, with the tables made, or the end of the test without a server.
macro_rules! database {
    ($pool:ident) => {
        let Some(($pool, _keep)) = database().await else {
            return;
        };
        Jobs::new(&$pool, Log::default()).run_due().await.unwrap();
    };
}

async fn count(pool: &Pool, what: &'static str) -> i64 {
    sqlx::query_scalar(what).fetch_one(pool).await.unwrap()
}

async fn saved(pool: &Pool) -> i64 {
    count(pool, "SELECT COUNT(*) FROM _cf_jobs").await
}

async fn change(pool: &Pool, sql: &'static str) {
    sqlx::query(sql).execute(pool).await.unwrap();
}

#[tokio::test]
async fn a_job_is_kept_or_lost_with_its_transaction() {
    database!(pool);
    let log = Log::default();
    let jobs = Jobs::new(&pool, log.clone()).register::<Note>();

    let mut tx = pool.begin().await.unwrap();
    jobs::enqueue(&mut tx, &note("lost")).await.unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(jobs.run_due().await.unwrap(), 0);

    let mut tx = pool.begin().await.unwrap();
    jobs::enqueue(&mut tx, &note("kept")).await.unwrap();
    tx.commit().await.unwrap();
    let mut connection = pool.acquire().await.unwrap();
    jobs::enqueue(&mut *connection, &note("connection")).await.unwrap();
    drop(connection);
    jobs::enqueue(&pool, &note("pool")).await.unwrap();

    assert_eq!(jobs.run_due().await.unwrap(), 3);
    let mut notes = log.notes().await;
    notes.sort();
    assert_eq!(notes, ["connection", "kept", "pool"]);
    assert_eq!(saved(&pool).await, 0, "a finished job leaves the table");
}

#[tokio::test]
async fn a_delayed_job_waits() {
    database!(pool);
    let log = Log::default();
    let jobs = Jobs::new(&pool, log.clone()).register::<Note>();
    jobs::enqueue_in(&pool, Duration::from_secs(3600), &note("later")).await.unwrap();
    assert_eq!(jobs.run_due().await.unwrap(), 0);
    change(&pool, "UPDATE _cf_jobs SET run_at = run_at - 3600000").await;
    assert_eq!(jobs.run_due().await.unwrap(), 1);
}

#[tokio::test]
async fn a_failed_job_waits_then_stays_with_its_error() {
    database!(pool);
    for (panic, message) in [(false, "the printer is on fire"), (true, "it panicked")] {
        let log = Log::default();
        let jobs = Jobs::new(&pool, log.clone()).register::<Fails>();
        jobs::enqueue(&pool, &Fails { panic }).await.unwrap();
        assert_eq!(jobs.run_due().await.unwrap(), 1);
        assert_eq!(jobs.run_due().await.unwrap(), 0, "it waits before the next try");
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM _cf_jobs WHERE failed_at IS NULL").await, 1);

        change(&pool, "UPDATE _cf_jobs SET run_at = 0").await;
        assert_eq!(jobs.run_due().await.unwrap(), 1);
        change(&pool, "UPDATE _cf_jobs SET run_at = 0").await;
        assert_eq!(jobs.run_due().await.unwrap(), 0, "ATTEMPTS is 2");

        let error: String = sqlx::query_scalar("SELECT error FROM _cf_jobs WHERE failed_at IS NOT NULL")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(error.contains(message), "{error}");
        let runs = log.runs.lock().await;
        assert_eq!(runs[0].0, runs[1].0, "the id is the same each time");
        assert_eq!((runs[0].1, runs[1].1), (1, 2));
        change(&pool, "DELETE FROM _cf_jobs").await;
    }
}

#[tokio::test]
async fn a_job_nobody_knows_waits_and_blocks_no_other() {
    database!(pool);
    let log = Log::default();
    let jobs = Jobs::new(&pool, log.clone()).register::<Note>();
    jobs::enqueue(&pool, &Unknown {}).await.unwrap();
    jobs::enqueue(&pool, &note("known")).await.unwrap();
    assert_eq!(jobs.run_due().await.unwrap(), 1);
    assert_eq!(count(&pool, "SELECT COUNT(*) FROM _cf_jobs WHERE attempts = 0").await, 1);
}

#[tokio::test]
async fn a_job_saved_with_fields_that_no_longer_read_fails_alone() {
    database!(pool);
    let jobs = Jobs::new(&pool, Log::default()).register::<Note>();
    jobs::enqueue(&pool, &note("old")).await.unwrap();
    change(&pool, "UPDATE _cf_jobs SET payload = '{}'").await;
    assert_eq!(jobs.run_due().await.unwrap(), 1);
    assert_eq!(count(&pool, "SELECT COUNT(*) FROM _cf_jobs WHERE error IS NOT NULL").await, 1);
}

#[tokio::test]
async fn two_instances_run_each_job_once() {
    database!(pool);
    let log = Log::default();
    for index in 0..40 {
        jobs::enqueue(&pool, &Note { text: format!("{index:02}"), millis: 5 }).await.unwrap();
    }
    let start = || Jobs::new(&pool, log.clone()).register::<Note>().workers(3).start();
    let (one, two) = tokio::join!(start(), start());
    log.wait_for(40).await;
    one.unwrap().stop().await;
    two.unwrap().stop().await;
    let mut notes = log.notes().await;
    notes.sort();
    assert_eq!(notes, (0..40).map(|index| format!("{index:02}")).collect::<Vec<_>>());
    assert!(log.most.load(Ordering::SeqCst) <= 6);
    assert_eq!(saved(&pool).await, 0);
}

#[tokio::test]
async fn the_job_of_a_dead_worker_is_picked_up_again() {
    database!(pool);
    jobs::enqueue(&pool, &note("again")).await.unwrap();
    // What a process that died in the middle leaves behind: a hold that nobody renews.
    change(
        &pool,
        "UPDATE _cf_jobs SET attempts = 1, locked_by = 'dead', run_at = run_at + 1500",
    )
    .await;
    let log = Log::default();
    let jobs = Jobs::new(&pool, log.clone()).register::<Note>();
    assert_eq!(jobs.run_due().await.unwrap(), 0, "it is still held");
    let workers = jobs.start().await.unwrap();
    log.wait_for(1).await;
    workers.stop().await;
    assert_eq!(log.runs.lock().await[0].1, 2, "the second attempt");
    assert_eq!(saved(&pool).await, 0);
}

#[tokio::test]
async fn a_job_longer_than_the_hold_is_not_taken_over() {
    database!(pool);
    let log = Log::default();
    let start = || {
        Jobs::new(&pool, log.clone())
            .register::<Note>()
            .takeover_after(Duration::from_secs(1))
            .start()
    };
    let (one, two) = (start().await.unwrap(), start().await.unwrap());
    jobs::enqueue(&pool, &Note { text: "long".to_owned(), millis: 3000 }).await.unwrap();
    log.wait_for(1).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    one.stop().await;
    two.stop().await;
    assert_eq!(log.notes().await, ["long"]);
    assert_eq!(log.most.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn stopping_finishes_the_running_job_and_takes_no_other() {
    database!(pool);
    let log = Log::default();
    let workers = Jobs::new(&pool, log.clone())
        .register::<Note>()
        .workers(1)
        .start()
        .await
        .unwrap();
    jobs::enqueue(&pool, &Note { text: "first".to_owned(), millis: 500 }).await.unwrap();
    while log.running.load(Ordering::SeqCst) == 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    jobs::enqueue(&pool, &note("second")).await.unwrap();
    workers.stop().await;
    assert_eq!(log.notes().await, ["first"]);
    assert_eq!(saved(&pool).await, 1, "the second waits for the next start");
}

#[tokio::test]
async fn a_schedule_runs_once_whatever_the_number_of_instances() {
    database!(pool);
    let log = Log::default();
    let jobs = || {
        Jobs::new(&pool, log.clone()).schedule(Schedule::daily(3, 0), &note("nightly"))
    };
    assert_eq!(jobs().run_due().await.unwrap(), 0, "its time has not come");

    // Three nights with nothing running are made up for by one run.
    change(&pool, "UPDATE _cf_schedules SET next_run = next_run - 259200000").await;
    let (a, b, c) = (jobs(), jobs(), jobs());
    let (a, b, c) = tokio::join!(a.run_due(), b.run_due(), c.run_due());
    assert_eq!(a.unwrap() + b.unwrap() + c.unwrap(), 1);
    assert_eq!(jobs().run_due().await.unwrap(), 0);
    assert_eq!(log.notes().await, ["nightly"]);

    // A new time replaces the old one, in the same row.
    let next = "SELECT next_run FROM _cf_schedules";
    let before = count(&pool, next).await;
    let moved = Jobs::new(&pool, log.clone()).schedule(Schedule::daily(4, 0), &note("nightly"));
    moved.run_due().await.unwrap();
    assert_ne!(count(&pool, next).await, before);
    assert_eq!(count(&pool, "SELECT COUNT(*) FROM _cf_schedules").await, 1);
}

#[tokio::test]
async fn two_jobs_with_one_name_do_not_start() {
    database!(pool);
    let twice = Jobs::new(&pool, Log::default()).register::<Note>().register::<Note>();
    let error = twice.start().await.unwrap_err();
    assert!(error.to_string().contains("`note`"), "{error}");
}
