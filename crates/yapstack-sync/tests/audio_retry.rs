// SPDX-License-Identifier: AGPL-3.0-only
//! Uploads that fail: which are tried again, after what pause, and what isn't sent twice.

use async_trait::async_trait;
use rusqlite::Connection;
use std::collections::{HashSet, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use yapstack_common::sync::{
    CompletenessResponse, PresignResponse, PullResponse, PushRequest, PushResponse,
};
use yapstack_sync::audio::{self, AudioSealContext, DrainStep, StuckUploads, Uploader};
use yapstack_sync::transport::{HttpTransport, MockRelay, SyncTransport, Timeouts};
use yapstack_sync::SyncError;

const SESSION: &str = "11111111-1111-4111-8111-111111111111";
const MIB: u64 = 1024 * 1024;

/// A [`MockRelay`] whose next audio requests fail as told.
#[derive(Default)]
struct Relay {
    inner: MockRelay,
    presign: Mutex<VecDeque<Option<SyncError>>>,
    put: Mutex<VecDeque<Option<SyncError>>>,
    /// Every request for this part fails after some of it was sent.
    broken: Mutex<Option<(String, u64)>>,
    /// The hashes asked about, in order.
    hashes: Mutex<Vec<String>>,
    puts: AtomicU64,
}

fn network() -> SyncError {
    SyncError::Network("refused".into())
}

fn cut(sent: u64) -> SyncError {
    SyncError::UploadCut {
        sent,
        error: Box::new(network()),
    }
}

#[async_trait]
impl SyncTransport for Relay {
    async fn push(&self, req: PushRequest) -> Result<PushResponse, SyncError> {
        self.inner.push(req).await
    }
    async fn pull(&self, since: i64, limit: i64) -> Result<PullResponse, SyncError> {
        self.inner.pull(since, limit).await
    }
    async fn completeness(&self) -> Result<CompletenessResponse, SyncError> {
        self.inner.completeness().await
    }
    async fn presign_audio(
        &self,
        sha256: &str,
        size: u64,
        part_id: &str,
        session_id: &str,
    ) -> Result<PresignResponse, SyncError> {
        self.hashes.lock().unwrap().push(sha256.into());
        if let Some(Some(e)) = self.presign.lock().unwrap().pop_front() {
            return Err(e);
        }
        if let Some((_, sent)) = self
            .broken
            .lock()
            .unwrap()
            .as_ref()
            .filter(|b| b.0 == part_id)
        {
            return Err(cut(*sent));
        }
        self.inner
            .presign_audio(sha256, size, part_id, session_id)
            .await
    }
    async fn put_audio(&self, url: &str, path: &Path, len: u64) -> Result<(), SyncError> {
        self.puts.fetch_add(1, Ordering::SeqCst);
        if let Some(Some(e)) = self.put.lock().unwrap().pop_front() {
            return Err(e);
        }
        self.inner.put_audio(url, path, len).await
    }
}

struct Lane {
    dir: tempfile::TempDir,
    conn: Connection,
    relay: Relay,
    uploader: Uploader,
    ctx: AudioSealContext,
}

impl Lane {
    fn new() -> Self {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE session_audio_parts (id TEXT PRIMARY KEY, session_id TEXT NOT NULL);",
        )
        .unwrap();
        audio::ensure_queue_table(&conn).unwrap();
        Self {
            dir: tempfile::tempdir().unwrap(),
            conn,
            relay: Relay::default(),
            uploader: Uploader::default(),
            ctx: AudioSealContext {
                vault_key: [7; 32],
                tenant_id: [1; 16],
                epoch: 0,
            },
        }
    }

    /// A lane with recordings 1 to `n` waiting, oldest first.
    fn with(n: u128) -> Self {
        let lane = Self::new();
        for i in 1..=n {
            lane.save(i);
        }
        lane
    }

    fn save(&self, n: u128) {
        let path = self.file(n);
        std::fs::write(&path, format!("recording {n}")).unwrap();
        self.conn
            .execute(
                "INSERT INTO session_audio_parts VALUES (?1, ?2)",
                [part(n).as_str(), SESSION],
            )
            .unwrap();
        audio::enqueue_on_save(&self.conn, &part(n), path.to_str().unwrap(), SESSION).unwrap();
    }

    async fn is_given_up(&mut self, n: u128) {
        let step = self.step().await;
        assert!(
            matches!(&step, DrainStep::Failed { part_id, .. } if *part_id == part(n)),
            "{step:?}"
        );
        assert_eq!(self.state(n), "failed");
    }

    fn file(&self, n: u128) -> PathBuf {
        self.dir.path().join(format!("{n}.wav"))
    }

    async fn step_with(&mut self, relay: &dyn SyncTransport) -> DrainStep {
        let open = |path: &str, _: &str| std::fs::File::open(path);
        let temp = self.dir.path().join("tmp");
        self.uploader
            .drain_one(&self.conn, relay, &self.ctx, &temp, &open)
            .await
            .unwrap()
    }

    async fn step(&mut self) -> DrainStep {
        let relay = std::mem::take(&mut self.relay);
        let step = self.step_with(&relay).await;
        self.relay = relay;
        step
    }

    /// One failing try of recording `n`, and the pause after it in seconds.
    async fn waits(&mut self, n: u128) -> u64 {
        match self.step().await {
            DrainStep::Waiting { part_id, pause, .. } if part_id == part(n) => pause.as_secs(),
            other => panic!("{other:?}"),
        }
    }

    async fn uploads(&mut self, n: u128) {
        let step = self.step().await;
        assert!(
            matches!(&step, DrainStep::Uploaded { part_id, .. } if *part_id == part(n)),
            "{step:?}"
        );
    }

    fn state(&self, n: u128) -> String {
        self.conn
            .query_row(
                "SELECT state FROM _yapstack_audio_upload_queue WHERE part_id=?1",
                [part(n)],
                |r| r.get(0),
            )
            .unwrap()
    }

    fn sealed_files(&self) -> usize {
        std::fs::read_dir(self.dir.path().join("tmp")).map_or(0, Iterator::count)
    }

    fn hashes(&self) -> usize {
        let asked = self.relay.hashes.lock().unwrap();
        asked.iter().collect::<HashSet<_>>().len()
    }

    fn presign_fails(&self, times: usize) {
        let mut next = self.relay.presign.lock().unwrap();
        next.extend((0..times).map(|_| Some(network())));
    }
}

fn part(n: u128) -> String {
    uuid::Uuid::from_u128(n).to_string()
}

/// An HTTP server that gives `answers` in order, one per connection: a status with headers and
/// a body, or nothing before it hangs up.
fn server(answers: Vec<Option<(u16, &'static str, String)>>) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for answer in answers {
            let (mut sock, _) = listener.accept().unwrap();
            let (mut head, mut byte) = (Vec::new(), [0u8; 1]);
            while !head.ends_with(b"\r\n\r\n") && sock.read(&mut byte).unwrap_or(0) == 1 {
                head.push(byte[0]);
            }
            let length = String::from_utf8_lossy(&head)
                .to_lowercase()
                .lines()
                .find_map(|l| l.strip_prefix("content-length:")?.trim().parse().ok())
                .unwrap_or(0);
            let _ = std::io::copy(&mut (&mut sock).take(length), &mut std::io::sink());
            if let Some((status, headers, body)) = answer {
                let _ = write!(
                    sock,
                    "HTTP/1.1 {status} X\r\nconnection: close\r\ncontent-length: {}\r\n{headers}\r\n{body}",
                    body.len()
                );
            }
        }
    });
    format!("http://{addr}")
}

/// Each kind of failure, from the relay and from its storage, over real HTTP.
#[tokio::test]
async fn only_failures_that_can_pass_are_tried_again() {
    let status = |s: u16| Some((s, "", String::new()));
    let quota = Some((429, "", r#"{"code":"quota_exceeded"}"#.to_string()));
    let limited = Some((429, "", r#"{"code":"rate_limited"}"#.to_string()));
    let asked = |s| Some((429, s, String::new()));
    let mut kinds = vec![
        (None, Some(8)),
        (limited, Some(8)),
        (asked("retry-after: 100\r\n"), Some(100)),
        (asked("retry-after: 2\r\n"), Some(8)),
        (asked("retry-after: 99999999999999\r\n"), Some(3600)),
        (asked("retry-after: soon\r\n"), Some(8)),
        (quota, None),
    ];
    kinds.extend([408, 500, 502, 503, 504].map(|s| (status(s), Some(8))));
    kinds.extend([400, 403, 404, 409, 413, 426, 507].map(|s| (status(s), None)));
    for (answer, pause) in kinds {
        for from_storage in [false, true] {
            let mut lane = Lane::with(1);
            let url = if from_storage {
                let storage = server(vec![answer.clone()]);
                let presigned = format!(
                    r#"{{"already_exists":false,"upload_url":"{storage}/x?signature=s3cret","object_key":"k","content_length":1}}"#
                );
                server(vec![Some((
                    200,
                    "content-type: application/json\r\n",
                    presigned,
                ))])
            } else {
                server(vec![answer.clone()])
            };
            let step = lane.step_with(&HttpTransport::new(url, "t")).await;
            let what = format!("{answer:?} from storage: {from_storage}: {step:?}");
            assert!(!what.contains("s3cret"), "{what}");
            match (step, pause) {
                (DrainStep::Waiting { pause, .. }, Some(want)) => {
                    assert_eq!(pause.as_secs(), want, "{what}");
                    assert_eq!(lane.state(1), "pending", "{what}");
                }
                (DrainStep::Failed { .. }, None) => assert_eq!(lane.state(1), "failed", "{what}"),
                _ => panic!("{what}"),
            }
        }
    }

    // Only the relay's own 401 is about the sign-in. Storage has no sign-in to renew.
    let mut lane = Lane::with(1);
    let relay = HttpTransport::new(server(vec![status(401)]), "t");
    assert!(matches!(
        lane.step_with(&relay).await,
        DrainStep::Waiting { .. }
    ));
    let nobody = HttpTransport::new("http://127.0.0.1:1", "t");
    assert!(matches!(
        lane.step_with(&nobody).await,
        DrainStep::Waiting { .. }
    ));
}

#[tokio::test]
async fn a_local_error_fails_once_and_lets_the_next_one_go() {
    let mut lane = Lane::with(2);
    std::fs::rename(lane.file(1), lane.dir.path().join("elsewhere")).unwrap();
    assert!(matches!(lane.step().await, DrainStep::Failed { .. }));
    lane.uploads(2).await;
    assert_eq!(lane.step().await, DrainStep::Idle);
    assert_eq!(lane.state(1), "failed");
}

/// An outage with several waiting: longer and longer pauses, one file encrypted, once, and
/// nothing marked failed.
#[tokio::test]
async fn an_outage_costs_one_encryption_and_ends_without_a_retry() {
    let mut lane = Lane::with(3);
    lane.presign_fails(9);
    let mut pauses = vec![];
    for n in 1..=9 {
        pauses.push(lane.waits(1).await);
        let stuck = if n < 5 {
            StuckUploads::None
        } else {
            StuckUploads::All
        };
        assert_eq!(lane.uploader.stuck(), stuck, "after {n}");
    }
    assert_eq!(pauses, [8, 16, 32, 64, 128, 256, 300, 300, 300]);
    assert_eq!((lane.hashes(), lane.sealed_files()), (1, 1));
    assert_eq!(audio::lane_status(&lane.conn).unwrap().pending, 3);

    for n in 1..=3 {
        lane.uploads(n).await;
        assert_eq!(lane.uploader.stuck(), StuckUploads::None);
    }
    assert_eq!(lane.step().await, DrainStep::Idle);
    assert_eq!((lane.hashes(), lane.sealed_files()), (3, 0));
}

#[tokio::test]
async fn a_success_a_retry_and_the_relay_coming_back_start_the_pauses_over() {
    let mut lane = Lane::with(2);
    lane.presign_fails(6);
    for _ in 0..5 {
        lane.waits(1).await;
    }
    lane.uploader.relay_is_back();
    assert_eq!(lane.uploader.stuck(), StuckUploads::None);
    assert_eq!(lane.waits(1).await, 8);
    lane.uploads(1).await;
    lane.presign_fails(3);
    assert_eq!(lane.waits(2).await, 8);
    assert_eq!(lane.waits(2).await, 16);
    lane.uploader.retry();
    assert_eq!(lane.waits(2).await, 8);
    lane.uploads(2).await;
}

/// The upload arrived but its answer didn't. The next try finds it by its hash.
#[tokio::test]
async fn an_upload_that_arrived_without_an_answer_is_not_sent_again() {
    struct AnswerLost(Relay);
    #[async_trait]
    impl SyncTransport for AnswerLost {
        async fn push(&self, req: PushRequest) -> Result<PushResponse, SyncError> {
            self.0.push(req).await
        }
        async fn pull(&self, since: i64, limit: i64) -> Result<PullResponse, SyncError> {
            self.0.pull(since, limit).await
        }
        async fn completeness(&self) -> Result<CompletenessResponse, SyncError> {
            self.0.completeness().await
        }
        async fn presign_audio(
            &self,
            sha256: &str,
            size: u64,
            part_id: &str,
            session_id: &str,
        ) -> Result<PresignResponse, SyncError> {
            self.0
                .presign_audio(sha256, size, part_id, session_id)
                .await
        }
        async fn put_audio(&self, url: &str, path: &Path, len: u64) -> Result<(), SyncError> {
            self.0.put_audio(url, path, len).await?;
            Err(cut(len))
        }
    }
    let mut lane = Lane::with(1);
    let relay = AnswerLost(Relay::default());
    assert!(matches!(
        lane.step_with(&relay).await,
        DrainStep::Waiting { .. }
    ));
    assert!(matches!(
        lane.step_with(&relay).await,
        DrainStep::Uploaded {
            already_exists: true,
            ..
        }
    ));
    assert_eq!(relay.0.puts.load(Ordering::SeqCst), 1);
    let asked = relay.0.hashes.lock().unwrap();
    assert_eq!(asked[0], asked[1]);
    assert_eq!(relay.0.inner.audio_refcount(&asked[0]), 1);
}

/// One recording that always fails lets the others go, also those saved later, and is tried
/// again after them. It isn't encrypted again for that.
#[tokio::test]
async fn a_recording_that_always_fails_goes_behind_the_others() {
    let mut lane = Lane::with(3);
    *lane.relay.broken.lock().unwrap() = Some((part(1), 100));
    for _ in 0..5 {
        lane.waits(1).await;
    }
    lane.uploads(2).await;
    lane.uploads(3).await;
    for new in 4..=6 {
        for _ in 0..new {
            lane.waits(1).await;
        }
        lane.save(new);
        lane.uploads(new).await;
        assert_eq!(lane.sealed_files(), 1);
    }
    for _ in 0..5 {
        lane.waits(1).await;
    }
    assert_eq!(lane.uploader.stuck(), StuckUploads::All);
    assert_eq!(lane.hashes(), 6);
    *lane.relay.broken.lock().unwrap() = None;
    lane.uploads(1).await;
    assert_eq!(lane.sealed_files(), 0);
}

/// Neither blocks the other, and neither is encrypted again: at most two files.
#[tokio::test]
async fn two_recordings_that_always_fail_take_turns() {
    let mut lane = Lane::with(3);
    lane.uploads(1).await;
    for turn in 0..6 {
        for _ in 0..5 {
            let failing = 2 + turn % 2;
            *lane.relay.broken.lock().unwrap() = Some((part(failing), 100));
            lane.waits(failing).await;
        }
    }
    assert_eq!((lane.hashes(), lane.sealed_files()), (3, 2));
    *lane.relay.broken.lock().unwrap() = None;
    lane.uploads(2).await;
    lane.uploads(3).await;
}

#[tokio::test]
async fn never_more_than_two_files_are_kept() {
    let mut lane = Lane::with(4);
    for failing in 1..=4 {
        *lane.relay.broken.lock().unwrap() = Some((part(failing), 100));
        for _ in 0..5 {
            lane.waits(failing).await;
            assert_eq!(lane.sealed_files(), failing.min(2) as usize);
        }
    }
}

/// Two recordings can have the same length and time.
#[tokio::test]
async fn a_kept_file_is_never_used_for_another_recording() {
    let mut lane = Lane::with(2);
    let saved = std::time::SystemTime::now();
    for n in 1..=2 {
        let file = std::fs::File::options().write(true).open(lane.file(n));
        file.unwrap().set_modified(saved).unwrap();
    }
    *lane.relay.broken.lock().unwrap() = Some((part(1), 100));
    for _ in 0..5 {
        lane.waits(1).await;
    }
    lane.uploads(2).await;
    let asked = lane.relay.hashes.lock().unwrap().clone();
    assert_ne!(asked[4], asked[5]);
}

/// Sending it every few minutes would use up a metered connection. Tries that don't reach the
/// relay in between neither count nor start the count over.
#[tokio::test]
async fn a_recording_is_given_up_once_its_failures_used_too_much_data() {
    // (sent each time, tries)
    for (sent, tries) in [(300 * MIB, 5), (17 * MIB, 5), (10 * MIB, 7), (MIB, 64)] {
        let mut lane = Lane::with(2);
        lane.conn
            .execute(
                "DELETE FROM _yapstack_audio_upload_queue WHERE part_id=?1",
                [part(2)],
            )
            .unwrap();
        for again in 0..2 {
            *lane.relay.broken.lock().unwrap() = Some((part(1), sent));
            for n in 1..tries {
                lane.waits(1).await;
                if n % 3 == 0 {
                    lane.presign_fails(1);
                    lane.waits(1).await;
                }
            }
            lane.is_given_up(1).await;
            assert_eq!(lane.sealed_files(), 0);
            assert_eq!(lane.step().await, DrainStep::Idle, "{again}");
            audio::retry_failed(&lane.conn).unwrap();
            lane.uploader.retry();
        }
        // Retry before that starts the count over, too.
        for _ in 0..2 {
            for _ in 1..tries {
                lane.waits(1).await;
            }
            lane.uploader.retry();
        }
        *lane.relay.broken.lock().unwrap() = None;
        lane.uploads(1).await;
    }
}

/// Also when the storage takes all of it each time and only then says it is busy.
#[tokio::test]
async fn data_sent_to_a_busy_storage_counts() {
    let mut lane = Lane::with(1);
    for _ in 0..5 {
        let error = Box::new(SyncError::RateLimited {
            retry_after: Some(Duration::from_secs(400)),
        });
        let sent = 20 * MIB;
        let cut = SyncError::UploadCut { sent, error };
        lane.relay.put.lock().unwrap().push_back(Some(cut));
    }
    for _ in 0..4 {
        assert_eq!(lane.waits(1).await, 400);
    }
    lane.is_given_up(1).await;
}

/// The storage sent the upload elsewhere, so it has nothing, whatever that other place answers.
#[tokio::test]
async fn an_upload_that_is_redirected_was_not_stored() {
    use yapstack_sync::snapshot::SnapshotMeta;
    for status in [300, 301, 302, 303, 304, 307, 308] {
        let elsewhere = server(vec![Some((200, "", String::new())); 3]);
        let location: &'static str = format!("location: {elsewhere}/y?signature=s3cret\r\n").leak();
        let storage = server(vec![Some((status, location, String::new())); 2]);
        let json = |fields: &str| {
            let body = format!(r#"{{"upload_url":"{storage}/x?signature=s3cret",{fields}}}"#);
            Some((200, "content-type: application/json\r\n", body))
        };
        let relay = server(vec![
            json(r#""already_exists":false,"object_key":"k","content_length":1"#),
            json(r#""already_exists":false,"object_key":"k","content_length":1,"generation":1"#),
        ]);
        let relay = HttpTransport::new(relay, "t");
        let mut lane = Lane::with(1);
        let step = lane.step_with(&relay).await;
        assert!(
            matches!(step, DrainStep::Failed { .. }),
            "{status}: {step:?}"
        );
        assert!(!format!("{step:?}").contains("s3cret"), "{step:?}");
        assert_eq!(lane.state(1), "failed");

        let meta = SnapshotMeta {
            generation: 1,
            baseline_seq: 1,
        };
        let snapshot = relay.put_snapshot(meta, b"x").await;
        let why = format!("{snapshot:?}");
        assert!(why.contains(&status.to_string()), "{status}: {why}");
    }
}

/// A busy server that never finishes its answer doesn't hold up the lane, or signing out.
#[tokio::test]
async fn a_refusal_that_never_ends_is_given_up_on() {
    let limits = Timeouts {
        connect: Duration::from_secs(5),
        read: Duration::from_millis(400),
        upload_idle: Duration::from_secs(5),
    };
    for from_storage in [false, true] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut held = Vec::new();
            for sock in listener.incoming() {
                let mut sock = sock.unwrap();
                let mut request = [0; 4096];
                let _ = sock.read(&mut request);
                let _ = sock.write_all(
                    b"HTTP/1.1 429 X\r\nretry-after: 100\r\ncontent-length: 50\r\n\r\n{",
                );
                held.push(sock);
            }
        });
        if from_storage {
            let presigned = format!(
                r#"{{"already_exists":false,"upload_url":"{url}/x","object_key":"k","content_length":1}}"#
            );
            url = server(vec![Some((
                200,
                "content-type: application/json\r\n",
                presigned,
            ))]);
        }
        let mut lane = Lane::with(1);
        let relay = HttpTransport::with_timeouts(url, "t", limits);
        let step = tokio::time::timeout(Duration::from_secs(10), lane.step_with(&relay)).await;
        assert!(
            matches!(step, Ok(DrainStep::Waiting { pause, .. }) if pause.as_secs() == 100),
            "from storage: {from_storage}: {step:?}"
        );
    }
}

#[tokio::test]
async fn deleted_recordings_leave_the_queue_during_a_pause() {
    let mut lane = Lane::with(3);
    std::fs::rename(lane.file(1), lane.dir.path().join("elsewhere")).unwrap();
    lane.is_given_up(1).await;
    lane.presign_fails(1);
    lane.waits(2).await;
    lane.uploader.drop_deleted(&lane.conn).unwrap();
    let status = audio::lane_status(&lane.conn).unwrap();
    assert_eq!((status.failed, status.pending), (1, 2));
    lane.conn
        .execute("DELETE FROM session_audio_parts WHERE id<>?1", [part(3)])
        .unwrap();
    lane.uploader.drop_deleted(&lane.conn).unwrap();
    let status = audio::lane_status(&lane.conn).unwrap();
    assert_eq!((status.failed, status.pending), (0, 1));
    assert_eq!(lane.sealed_files(), 0);
    lane.uploads(3).await;
}

#[tokio::test]
async fn rechecks_pause_and_stop_after_a_refusal() {
    let mut lane = Lane::with(2);
    lane.uploads(1).await;
    lane.uploads(2).await;
    audio::recheck_uploaded(&lane.conn).unwrap();
    lane.presign_fails(5);
    for want in [8, 16, 32, 64, 128] {
        assert_eq!(lane.waits(1).await, want);
        assert_eq!(lane.state(1), "recheck");
    }

    let refused = SyncError::Transport("refused".into());
    lane.relay.presign.lock().unwrap().push_back(Some(refused));
    assert!(matches!(lane.step().await, DrainStep::Failed { .. }));
    lane.uploader.relay_is_back();
    let asked = lane.relay.hashes.lock().unwrap().len();
    assert_eq!(lane.step().await, DrainStep::Idle);
    assert_eq!(lane.relay.hashes.lock().unwrap().len(), asked);
    assert_eq!(lane.uploader.stuck(), StuckUploads::Rechecks);
    assert_eq!(
        (lane.state(1), lane.state(2)),
        ("recheck".into(), "recheck".into())
    );

    lane.uploader.retry();
    assert_eq!(lane.uploader.stuck(), StuckUploads::None);
    for _ in 0..2 {
        let step = lane.step().await;
        assert!(
            matches!(step, DrainStep::Rechecked { present: true, .. }),
            "{step:?}"
        );
    }
    assert_eq!(lane.step().await, DrainStep::Idle);
}

/// The encrypted file is used again only for the same recording under the same key.
#[tokio::test]
async fn a_kept_file_is_not_used_after_a_change() {
    type Change = fn(&mut Lane);
    let changes: [(&str, Change); 5] = [
        ("key", |l| l.ctx.vault_key = [8; 32]),
        ("key number", |l| l.ctx.epoch = 1),
        ("account", |l| l.ctx.tenant_id = [2; 16]),
        ("recording", |l| {
            std::fs::write(l.file(1), "other words").unwrap();
            let file = std::fs::File::options()
                .write(true)
                .open(l.file(1))
                .unwrap();
            file.set_modified(std::time::SystemTime::now() + Duration::from_secs(9))
                .unwrap();
        }),
        ("file", |l| {
            let kept = std::fs::read_dir(l.dir.path().join("tmp")).unwrap().next();
            std::fs::rename(kept.unwrap().unwrap().path(), l.dir.path().join("x")).unwrap();
        }),
    ];
    for (what, change) in changes {
        let mut lane = Lane::with(1);
        lane.presign_fails(1);
        lane.waits(1).await;
        change(&mut lane);
        lane.uploads(1).await;
        assert_eq!(lane.hashes(), 2, "{what}");
        assert_eq!(lane.sealed_files(), 0, "{what}");
    }
}

#[tokio::test]
async fn a_kept_file_goes_with_its_recording_with_the_lane_and_when_the_disk_is_full() {
    let mut lane = Lane::with(2);
    lane.presign_fails(1);
    lane.waits(1).await;
    assert_eq!(lane.sealed_files(), 1);
    lane.conn
        .execute("DELETE FROM session_audio_parts WHERE id=?1", [part(1)])
        .unwrap();
    assert!(matches!(
        lane.step().await,
        DrainStep::DroppedDeleted { .. }
    ));
    assert_eq!(lane.sealed_files(), 0);

    lane.presign_fails(1);
    lane.waits(2).await;
    assert_eq!(lane.sealed_files(), 1);
    lane.uploader = Uploader::default();
    assert_eq!(lane.sealed_files(), 0);

    let free = Arc::new(AtomicU64::new(audio::NO_SPACE_HEADROOM_BYTES - 1));
    let left = free.clone();
    lane.uploader = Uploader::new(Box::new(move |_| Some(left.load(Ordering::SeqCst))));
    lane.presign_fails(2);
    lane.waits(2).await;
    assert_eq!(lane.sealed_files(), 0);
    free.fetch_add(1, Ordering::SeqCst);
    lane.waits(2).await;
    assert_eq!(lane.sealed_files(), 1);
    lane.uploads(2).await;
}
