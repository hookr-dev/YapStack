// SPDX-License-Identifier: AGPL-3.0-only
//! The pairing mailbox (CRYPTO_SPEC §15.8): six write-once slots that two devices pass
//! encrypted messages through, for five minutes at most.
//!
//! In memory only, so nothing reaches the database or a backup, and a restart ends every
//! session. Single-process, like the rate limiter and the wakeup hub.
//!
//! The relay can't read the messages and learns nothing from them. What it has to hold is the
//! cost: a stranger who doesn't know a session id stores nothing here, and everything that is
//! stored is bounded by the constants below (about 96 MiB when full).

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;
use uuid::Uuid;

pub const MAX_MESSAGE: usize = 4096;
pub const SESSION_LIFE: Duration = Duration::from_secs(5 * 60);
/// How long a session stays after its last message, so that a lost reply can be retried.
pub const LIFE_AFTER_LAST: Duration = Duration::from_secs(60);
/// How long a read waits for a message.
pub const READ_WAIT: Duration = Duration::from_secs(25);
/// All sessions on this relay.
///
/// A session holds at most six 4 KiB messages, so a full relay holds about 96 MiB. A pairing
/// lasts a minute or two, so 4,096 at once is about 2,000 new devices a minute, far more than
/// a relay is expected to see. Filling it takes 1,024 accounts, each with an approved device
/// and a live sign-in (four sessions an account), from 256 or more separate networks: the
/// limits below keep one IPv4 /24 or one IPv6 /48 to 16 sessions.
pub const MAX_SESSIONS: usize = 4096;
/// Sessions of one account at the same time, one for each device that shows a code.
pub const MAX_SESSIONS_PER_ACCOUNT: usize = 4;
/// Sessions opened from one address at the same time, so that a few addresses can't hold the
/// whole relay. An IPv6 address counts as its /64, which one customer often gets whole.
pub const MAX_SESSIONS_PER_ADDRESS: usize = 4;
/// IPv6 sessions from one /56 and from one /48 at the same time, on top of the /64 limit.
///
/// A home connection usually gets a /56 (256 /64s) and a business a /48, so the /64 limit
/// alone lets one customer hold 1024 sessions or more. 8 per /56 keeps a household at twice
/// what one /64 may hold. 16 per /48 keeps one site to 1.6% of the relay, so it takes 63
/// separate /48s to fill it, while a provider that puts many customers in one /48 still lets
/// 16 of them pair at once, each for a few minutes.
pub const MAX_SESSIONS_PER_PREFIX: [(u32, usize); 2] = [(56, 8), (48, 16)];
/// IPv4 sessions from one /24 at the same time, on top of the per-address limit. A rented
/// range is often a /24, which would otherwise hold 1,024. 16, as for an IPv6 /48.
pub const MAX_SESSIONS_PER_V4_24: usize = 16;
/// Reads waiting on one session at the same time. Two devices need two.
pub const MAX_WAITING: usize = 8;
/// While more than 80% of [`MAX_SESSIONS`] are open, the log warns at most this often.
pub const BUSY_WARNING_EVERY: Duration = Duration::from_secs(10 * 60);

pub type SessionId = [u8; 16];

/// The device that opened a session, from its access token.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Opener {
    pub tenant_id: Uuid,
    pub client_id: Uuid,
}

/// Where a session was opened from: an IPv4 address, or the /64 of an IPv6 one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Address(u128);

impl Address {
    /// From the client address the rate limiter uses. Anything that doesn't parse shares one.
    #[must_use]
    pub fn of(ip: &str) -> Self {
        let v6 = match ip.parse::<IpAddr>() {
            Ok(IpAddr::V4(v4)) => return Address(u128::from(v4.to_ipv6_mapped())),
            Ok(IpAddr::V6(v6)) => v6,
            Err(_) => return Address(0),
        };
        match v6.to_ipv4_mapped() {
            Some(v4) => Address(u128::from(v4.to_ipv6_mapped())),
            None => Address(u128::from(v6) & (u128::MAX << 64)),
        }
    }

    /// A rate-limit key for this address, so that an IPv6 client counts as its /64 there too.
    #[must_use]
    pub fn as_key(self) -> String {
        format!("{:032x}", self.0)
    }

    fn is_v4(self) -> bool {
        (self.0 >> 32) == 0xffff
    }

    /// The first `bits` bits are the same, and both are IPv6.
    fn same_prefix(self, other: Address, bits: u32) -> bool {
        !self.is_v4() && !other.is_v4() && (self.0 ^ other.0) >> (128 - bits) == 0
    }

    /// Both are IPv4 addresses in the same /24.
    fn same_v4_24(self, other: Address) -> bool {
        self.is_v4() && other.is_v4() && (self.0 ^ other.0) >> 8 == 0
    }
}

/// M1 to M6. N, the new device, writes M1, M3 and M6. T, which opened the session, writes the
/// others.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Slot(usize);

impl Slot {
    const LAST: Slot = Slot(5);

    #[must_use]
    pub fn new(number: u8) -> Option<Self> {
        (1..=6).contains(&number).then(|| Slot(number as usize - 1))
    }

    #[must_use]
    pub fn is_openers(self) -> bool {
        matches!(self.0, 1 | 3 | 4)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum MailboxError {
    /// No such session: never opened, over, cancelled, or not this caller's to write to.
    Gone,
    /// The slot already holds a different message.
    Taken,
    /// This account already has as many sessions as it may.
    AccountFull,
    /// As many sessions as one address may have are open from this one.
    AddressFull,
    /// The relay already holds as many sessions as it may.
    Full,
    /// Too many reads are waiting on this session.
    TooManyWaiting,
}

/// Why a session ended, for the log. It names neither the session nor anyone in it (§15.12).
#[derive(Debug, Clone, Copy)]
enum End {
    Finished,
    Expired,
    Cancelled,
    Replaced,
}

struct Session {
    opener: Opener,
    address: Address,
    expires_at: Instant,
    messages: [Option<Arc<[u8]>>; 6],
    /// Dropping it, with the session, wakes every waiting read.
    changed: watch::Sender<()>,
}

#[derive(Default)]
pub struct Mailbox {
    sessions: Mutex<HashMap<SessionId, Session>>,
    /// When the log last said the relay was nearly full.
    busy_warned_at: Mutex<Option<Instant>>,
}

impl Mailbox {
    fn lock(&self) -> MutexGuard<'_, HashMap<SessionId, Session>> {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Open `id` for `opener`, from `address`, ending the session that device had before.
    ///
    /// # Errors
    /// [`MailboxError::Taken`] if the id is in use, also by this device: a session is never
    /// overwritten, and after a lost reply the device makes a new code. Or one of the limits.
    /// When the relay is full, a device that opens a new session loses its old one and gets
    /// none, so nobody can keep a place by opening again and again.
    pub fn open(
        self: &Arc<Self>,
        id: SessionId,
        opener: Opener,
        address: Address,
    ) -> Result<(), MailboxError> {
        let mut sessions = self.lock();
        if sessions.contains_key(&id) {
            return Err(MailboxError::Taken);
        }
        let full = sessions.len() >= MAX_SESSIONS;
        let previous = sessions
            .iter()
            .find(|(_, s)| s.opener == opener)
            .map(|(id, _)| *id);
        if let Some(previous) = previous {
            end(&mut sessions, &previous, End::Replaced);
        }
        let of_account = sessions
            .values()
            .filter(|s| s.opener.tenant_id == opener.tenant_id)
            .count();
        if of_account >= MAX_SESSIONS_PER_ACCOUNT {
            return Err(MailboxError::AccountFull);
        }
        let of_address = sessions.values().filter(|s| s.address == address).count();
        if of_address >= MAX_SESSIONS_PER_ADDRESS {
            return Err(MailboxError::AddressFull);
        }
        for (bits, max) in MAX_SESSIONS_PER_PREFIX {
            let of_prefix = sessions
                .values()
                .filter(|s| s.address.same_prefix(address, bits))
                .count();
            if of_prefix >= max {
                return Err(MailboxError::AddressFull);
            }
        }
        let of_v4_24 = sessions
            .values()
            .filter(|s| s.address.same_v4_24(address))
            .count();
        if of_v4_24 >= MAX_SESSIONS_PER_V4_24 {
            return Err(MailboxError::AddressFull);
        }
        if full {
            tracing::warn!(
                limit = MAX_SESSIONS,
                "pairing refused: the relay holds as many pairing sessions as it may"
            );
            return Err(MailboxError::Full);
        }
        let expires_at = Instant::now() + SESSION_LIFE;
        sessions.insert(
            id,
            Session {
                opener,
                address,
                expires_at,
                messages: Default::default(),
                changed: watch::Sender::new(()),
            },
        );
        self.end_expired_at(expires_at);
        if sessions.len() * 5 > MAX_SESSIONS * 4 {
            self.warn_busy(sessions.len());
        }
        Ok(())
    }

    /// Tell the operator that the relay is nearly full, once in [`BUSY_WARNING_EVERY`].
    fn warn_busy(&self, open: usize) {
        let mut warned_at = self
            .busy_warned_at
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if warned_at.is_some_and(|t| now < t + BUSY_WARNING_EVERY) {
            return;
        }
        *warned_at = Some(now);
        tracing::warn!(
            open,
            limit = MAX_SESSIONS,
            "pairing sessions are above 80% of the relay's limit"
        );
    }

    #[must_use]
    pub fn is_open(&self, id: &SessionId) -> bool {
        live(&mut self.lock(), id).is_ok()
    }

    /// Store `message`. `writer` is the caller's device if it showed a token. The same bytes
    /// again succeed and change nothing.
    ///
    /// # Errors
    /// [`MailboxError::Gone`], also for an opener's slot and another device's token, or
    /// [`MailboxError::Taken`].
    pub fn write(
        self: &Arc<Self>,
        id: &SessionId,
        slot: Slot,
        writer: Option<Opener>,
        message: &[u8],
    ) -> Result<(), MailboxError> {
        let mut sessions = self.lock();
        let session = live(&mut sessions, id)?;
        if slot.is_openers() && writer != Some(session.opener) {
            return Err(MailboxError::Gone);
        }
        match &session.messages[slot.0] {
            Some(stored) if **stored == *message => return Ok(()),
            Some(_) => return Err(MailboxError::Taken),
            None => {}
        }
        session.messages[slot.0] = Some(message.into());
        if slot == Slot::LAST {
            let soon = Instant::now() + LIFE_AFTER_LAST;
            if soon < session.expires_at {
                session.expires_at = soon;
                self.end_expired_at(soon);
            }
        }
        session.changed.send_replace(());
        Ok(())
    }

    /// The message in `slot`, waiting for it up to [`READ_WAIT`]. `None` if it didn't come.
    ///
    /// # Errors
    /// [`MailboxError::Gone`], also when the session ends during the wait, or
    /// [`MailboxError::TooManyWaiting`].
    pub async fn read(
        &self,
        id: &SessionId,
        slot: Slot,
    ) -> Result<Option<Arc<[u8]>>, MailboxError> {
        let give_up = Instant::now() + READ_WAIT;
        let mut changed = {
            let mut sessions = self.lock();
            let session = live(&mut sessions, id)?;
            if let Some(message) = &session.messages[slot.0] {
                return Ok(Some(message.clone()));
            }
            if session.changed.receiver_count() >= MAX_WAITING {
                return Err(MailboxError::TooManyWaiting);
            }
            session.changed.subscribe()
        };
        loop {
            match tokio::time::timeout_at(give_up, changed.changed()).await {
                Err(_) => return Ok(None),
                Ok(Err(_)) => return Err(MailboxError::Gone),
                Ok(Ok(())) => {}
            }
            let mut sessions = self.lock();
            if let Some(message) = &live(&mut sessions, id)?.messages[slot.0] {
                return Ok(Some(message.clone()));
            }
        }
    }

    /// End `opener`'s session. Anyone else's is left alone, and nothing says so.
    pub fn cancel(&self, id: &SessionId, opener: Opener) {
        let mut sessions = self.lock();
        if sessions.get(id).is_some_and(|s| s.opener == opener) {
            end(&mut sessions, id, End::Cancelled);
        }
    }

    /// Drop expired sessions at `when`, also if nobody asks for anything then.
    fn end_expired_at(self: &Arc<Self>, when: Instant) {
        let mailbox = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep_until(when).await;
            if let Some(mailbox) = mailbox.upgrade() {
                end_expired(&mut mailbox.lock());
            }
        });
    }
}

fn live<'a>(
    sessions: &'a mut HashMap<SessionId, Session>,
    id: &SessionId,
) -> Result<&'a mut Session, MailboxError> {
    sessions.get_mut(id).ok_or(MailboxError::Gone)
}

fn end(sessions: &mut HashMap<SessionId, Session>, id: &SessionId, why: End) {
    if let Some(session) = sessions.remove(id) {
        let messages = session.messages.iter().flatten().count();
        let why = if session.messages[Slot::LAST.0].is_some() {
            End::Finished
        } else {
            why
        };
        tracing::info!(messages, end = ?why, "pairing session ended");
    }
}

fn end_expired(sessions: &mut HashMap<SessionId, Session>) {
    let now = Instant::now();
    let expired: Vec<SessionId> = sessions
        .iter()
        .filter(|(_, s)| now >= s.expires_at)
        .map(|(id, _)| *id)
        .collect();
    for id in expired {
        end(sessions, &id, End::Expired);
    }
}

// The clock is paused: sleeping moves it, and the timers fire as they would.
#[cfg(test)]
mod tests {
    use super::*;

    const ID: SessionId = [7; 16];
    const HERE: Address = Address(1);

    /// Address number `n`, each a different one in a /24 of its own.
    fn at(n: usize) -> Address {
        Address::of(&format!(
            "{}.{}.{}.1",
            10 + (n >> 16),
            (n >> 8) & 255,
            n & 255
        ))
    }

    fn someone() -> Opener {
        Opener {
            tenant_id: Uuid::new_v4(),
            client_id: Uuid::new_v4(),
        }
    }

    fn slot(number: u8) -> Slot {
        Slot::new(number).unwrap()
    }

    fn held(mailbox: &Mailbox) -> usize {
        mailbox.sessions.lock().unwrap().len()
    }

    fn opened() -> (Arc<Mailbox>, Opener) {
        let (mailbox, t) = (Arc::new(Mailbox::default()), someone());
        mailbox.open(ID, t, HERE).unwrap();
        (mailbox, t)
    }

    std::thread_local! {
        static THREAD_LOG: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// Where the log goes in tests: a buffer for each thread, so a test reads only its own.
    struct ThreadLog;

    impl std::io::Write for ThreadLog {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            THREAD_LOG.with(|l| l.borrow_mut().extend_from_slice(bytes));
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Start reading this thread's log. One subscriber for every thread: a scoped one would
    /// miss events whose callsite another thread had already marked as unwanted.
    fn read_log() {
        static INSTALL: std::sync::Once = std::sync::Once::new();
        INSTALL.call_once(|| {
            let subscriber = tracing_subscriber::fmt()
                .with_writer(|| ThreadLog)
                .with_ansi(false)
                .finish();
            tracing::subscriber::set_global_default(subscriber).unwrap();
        });
        THREAD_LOG.with(|l| l.borrow_mut().clear());
    }

    /// The warnings in this thread's log that contain `text`.
    fn warnings(text: &str) -> usize {
        THREAD_LOG.with(|l| {
            String::from_utf8_lossy(&l.borrow())
                .lines()
                .filter(|l| l.contains("WARN") && l.contains(text))
                .count()
        })
    }

    /// Let spawned reads start and timers that are due run.
    async fn settle() {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_session_is_gone_after_five_minutes_whatever_happens_in_it() {
        let (mailbox, t) = opened();
        tokio::time::sleep(SESSION_LIFE - Duration::from_secs(1)).await;
        // Neither a message nor opening it again makes it last longer.
        mailbox.write(&ID, slot(1), None, b"m1").unwrap();
        assert_eq!(mailbox.open(ID, t, HERE), Err(MailboxError::Taken));
        let reader = {
            let mailbox = mailbox.clone();
            tokio::spawn(async move { mailbox.read(&ID, slot(2)).await })
        };
        settle().await;
        assert_eq!(held(&mailbox), 1);
        tokio::time::sleep(Duration::from_secs(1)).await;
        // Nobody asked for anything, and its memory is free.
        assert_eq!(held(&mailbox), 0);
        assert_eq!(reader.await.unwrap(), Err(MailboxError::Gone));
        assert_eq!(mailbox.read(&ID, slot(1)).await, Err(MailboxError::Gone));
    }

    #[tokio::test(start_paused = true)]
    async fn a_session_is_gone_a_minute_after_its_last_message() {
        let (mailbox, _) = opened();
        mailbox.write(&ID, slot(6), None, b"m6").unwrap();
        tokio::time::sleep(LIFE_AFTER_LAST - Duration::from_secs(1)).await;
        // Sent again because the reply was lost. That doesn't start the minute again.
        mailbox.write(&ID, slot(6), None, b"m6").unwrap();
        assert!(mailbox.read(&ID, slot(6)).await.unwrap().is_some());
        tokio::time::sleep(Duration::from_secs(1)).await;
        settle().await;
        assert_eq!(held(&mailbox), 0);

        // A last message in the last minute doesn't prolong the session.
        let (mailbox, _) = opened();
        tokio::time::sleep(SESSION_LIFE - Duration::from_secs(10)).await;
        mailbox.write(&ID, slot(6), None, b"m6").unwrap();
        tokio::time::sleep(Duration::from_secs(10)).await;
        settle().await;
        assert_eq!(held(&mailbox), 0);
    }

    /// The timer of a session that ended early must not end a later one with the same id.
    #[tokio::test(start_paused = true)]
    async fn an_old_timer_leaves_a_newer_session_alone() {
        let (mailbox, t) = opened();
        tokio::time::sleep(SESSION_LIFE / 2).await;
        mailbox.cancel(&ID, t);
        mailbox.open(ID, t, HERE).unwrap();
        tokio::time::sleep(SESSION_LIFE / 2).await;
        settle().await;
        assert!(mailbox.is_open(&ID));
    }

    #[tokio::test(start_paused = true)]
    async fn a_slot_is_written_once_and_read_as_written() {
        let (mailbox, t) = opened();
        for n in 1..=6 {
            let message = [n; 3];
            mailbox.write(&ID, slot(n), Some(t), &message).unwrap();
            mailbox.write(&ID, slot(n), Some(t), &message).unwrap();
            assert_eq!(
                mailbox.write(&ID, slot(n), Some(t), b"other"),
                Err(MailboxError::Taken)
            );
            for _ in 0..2 {
                let read = mailbox.read(&ID, slot(n)).await.unwrap().unwrap();
                assert_eq!(*read, message);
            }
        }
        assert!(Slot::new(0).is_none() && Slot::new(7).is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn the_openers_slots_are_for_the_opener() {
        let (mailbox, t) = opened();
        let same_account = Opener {
            client_id: Uuid::new_v4(),
            ..t
        };
        let same_device_id = Opener {
            tenant_id: Uuid::new_v4(),
            ..t
        };
        for n in [2, 4, 5] {
            for writer in [None, Some(same_account), Some(same_device_id)] {
                assert_eq!(
                    mailbox.write(&ID, slot(n), writer, b"x"),
                    Err(MailboxError::Gone)
                );
            }
        }
        for n in [1, 3, 6] {
            mailbox.write(&ID, slot(n), None, b"x").unwrap();
        }
        // Nor can anyone else take the session over or end it.
        for other in [same_account, same_device_id] {
            assert_eq!(mailbox.open(ID, other, HERE), Err(MailboxError::Taken));
        }
        mailbox.cancel(&ID, same_account);
        assert!(mailbox.is_open(&ID));
        mailbox.cancel(&ID, t);
        assert!(!mailbox.is_open(&ID));
    }

    #[tokio::test(start_paused = true)]
    async fn a_waiting_read_gets_its_message_or_stops_after_25_seconds() {
        let (mailbox, t) = opened();
        let read = |n| {
            let mailbox = mailbox.clone();
            tokio::spawn(async move { mailbox.read(&ID, slot(n)).await })
        };
        let start = Instant::now();
        let (second, fourth) = (read(2), read(4));
        tokio::time::sleep(Duration::from_secs(10)).await;
        mailbox.write(&ID, slot(2), Some(t), b"m2").unwrap();
        assert_eq!(*second.await.unwrap().unwrap().unwrap(), *b"m2");
        assert_eq!(start.elapsed().as_secs(), 10);
        // Another slot's message doesn't end the wait, nor start it again.
        assert_eq!(fourth.await.unwrap(), Ok(None));
        assert_eq!(start.elapsed().as_secs(), READ_WAIT.as_secs());

        let cancelled = read(4);
        settle().await;
        mailbox.cancel(&ID, t);
        assert_eq!(cancelled.await.unwrap(), Err(MailboxError::Gone));
    }

    #[tokio::test(start_paused = true)]
    async fn only_so_many_reads_wait_and_one_that_hangs_up_makes_room() {
        let (mailbox, _) = opened();
        let mut waiting: Vec<_> = (0..MAX_WAITING)
            .map(|_| {
                let mailbox = mailbox.clone();
                tokio::spawn(async move { mailbox.read(&ID, slot(2)).await })
            })
            .collect();
        settle().await;
        let one_more = || mailbox.read(&ID, slot(2));
        assert_eq!(one_more().await, Err(MailboxError::TooManyWaiting));
        waiting.pop().unwrap().abort();
        settle().await;
        assert_eq!(one_more().await, Ok(None));
    }

    #[tokio::test(start_paused = true)]
    async fn sessions_are_limited_by_device_by_account_and_in_total() {
        let mailbox = Arc::new(Mailbox::default());
        let id = |n: usize| (n as u128).to_be_bytes();
        let t = someone();
        // One device: a new session replaces the one before.
        mailbox.open(id(1), t, at(1)).unwrap();
        mailbox.open(id(2), t, at(1)).unwrap();
        assert!(!mailbox.is_open(&id(1)));
        assert_eq!(held(&mailbox), 1);
        // One account, also from different addresses.
        let another_device = || Opener {
            client_id: Uuid::new_v4(),
            ..t
        };
        for n in 1..MAX_SESSIONS_PER_ACCOUNT {
            mailbox
                .open(id(n + 2), another_device(), at(n + 1))
                .unwrap();
        }
        assert_eq!(
            mailbox.open(id(99), another_device(), at(99)),
            Err(MailboxError::AccountFull)
        );
        // Everybody.
        for n in held(&mailbox)..MAX_SESSIONS {
            mailbox.open(id(n + 100), someone(), at(n + 100)).unwrap();
        }
        assert_eq!(
            mailbox.open(id(99), someone(), at(99)),
            Err(MailboxError::Full)
        );
        // At worst this lasts until they expire.
        tokio::time::sleep(SESSION_LIFE).await;
        settle().await;
        assert_eq!(held(&mailbox), 0);
        mailbox.open(id(1), someone(), at(1)).unwrap();
    }

    /// The operator sees a relay filling up: one warning past 80%, again only after
    /// [`BUSY_WARNING_EVERY`], and one for each pairing the full relay refuses.
    #[tokio::test(start_paused = true)]
    async fn the_log_warns_as_the_relay_fills_up() {
        read_log();
        let (busy, full) = ("above 80%", "pairing refused");
        let mailbox = Arc::new(Mailbox::default());
        let id = |n: usize| (n as u128).to_be_bytes();
        let fill = |from: usize, to: usize| {
            for n in from..to {
                mailbox.open(id(n), someone(), at(n)).unwrap();
            }
        };
        let eighty = MAX_SESSIONS * 4 / 5;
        fill(0, eighty);
        assert_eq!(warnings(busy), 0);
        fill(eighty, MAX_SESSIONS);
        assert_eq!(warnings(busy), 1);
        for n in 0..3 {
            let refused = mailbox.open(id(MAX_SESSIONS + n), someone(), at(MAX_SESSIONS + n));
            assert_eq!(refused, Err(MailboxError::Full));
        }
        assert_eq!(warnings(full), 3);
        // The sessions expire; filling up again within the quiet time says nothing more.
        tokio::time::sleep(SESSION_LIFE).await;
        settle().await;
        fill(10_000, 10_000 + MAX_SESSIONS);
        assert_eq!(warnings(busy), 1);
        tokio::time::sleep(SESSION_LIFE).await;
        settle().await;
        fill(20_000, 20_000 + MAX_SESSIONS);
        assert_eq!(warnings(busy), 2);
    }

    /// Opening again and again keeps no place on a full relay.
    #[tokio::test(start_paused = true)]
    async fn a_device_that_opens_again_on_a_full_relay_gives_up_its_place() {
        let mailbox = Arc::new(Mailbox::default());
        let id = |n: usize| (n as u128).to_be_bytes();
        let holder = someone();
        mailbox.open(id(0), holder, at(0)).unwrap();
        for n in 1..MAX_SESSIONS {
            mailbox.open(id(n), someone(), at(n)).unwrap();
        }
        assert_eq!(
            mailbox.open(id(MAX_SESSIONS), holder, at(0)),
            Err(MailboxError::Full)
        );
        assert!(!mailbox.is_open(&id(0)));
        // The place it left is somebody else's now.
        mailbox
            .open(id(MAX_SESSIONS + 1), someone(), at(MAX_SESSIONS + 1))
            .unwrap();
        assert_eq!(held(&mailbox), MAX_SESSIONS);
    }

    /// Many accounts behind one address hold only that address's share, and someone else can
    /// still pair.
    #[tokio::test(start_paused = true)]
    async fn one_address_holds_only_its_share() {
        let mailbox = Arc::new(Mailbox::default());
        let id = |n: usize| (n as u128).to_be_bytes();
        let attacker = Address::of("2001:db8:1:2::1");
        for n in 0..MAX_SESSIONS_PER_ADDRESS {
            mailbox.open(id(n), someone(), attacker).unwrap();
        }
        // Another address in the same /64 is the same.
        let same_64 = Address::of("2001:db8:1:2:ffff::9");
        assert_eq!(same_64, attacker);
        assert_eq!(
            mailbox.open(id(50), someone(), same_64),
            Err(MailboxError::AddressFull)
        );
        assert_eq!(held(&mailbox), MAX_SESSIONS_PER_ADDRESS);
        // An ordinary user elsewhere opens a session.
        mailbox
            .open(id(60), someone(), Address::of("2001:db8:1:3::1"))
            .unwrap();
        mailbox
            .open(id(61), someone(), Address::of("198.51.100.7"))
            .unwrap();
        // An IPv4 address seen as IPv6 is the same address.
        assert_eq!(
            Address::of("::ffff:198.51.100.7"),
            Address::of("198.51.100.7")
        );
        assert_ne!(Address::of("198.51.100.7"), Address::of("198.51.100.8"));
    }

    /// One home connection's /56 holds at most 8 sessions, across all its /64s, and one /48 at
    /// most 16. A /64 in another prefix, and an IPv4 address, still get in.
    #[tokio::test(start_paused = true)]
    async fn a_whole_ipv6_prefix_holds_only_its_share() {
        let mailbox = Arc::new(Mailbox::default());
        let id = |n: usize| (n as u128).to_be_bytes();
        let mut opened = 0;
        // Every /64 of 2001:db8:1:100::/56, each of them as full as it may be.
        for net in 0..256 {
            for host in 0..MAX_SESSIONS_PER_ADDRESS {
                let address = Address::of(&format!("2001:db8:1:1{net:02x}::{host}"));
                if mailbox
                    .open(id(1_000_000 + net * 16 + host), someone(), address)
                    .is_ok()
                {
                    opened += 1;
                }
            }
        }
        assert_eq!(opened, 8);
        assert_eq!(
            mailbox.open(id(1), someone(), Address::of("2001:db8:1:1ff::1")),
            Err(MailboxError::AddressFull)
        );
        // Other /56s of the same /48 make it up to 16.
        for n in 0..8 {
            let address = Address::of(&format!("2001:db8:1:{:x}00::1", n + 2));
            mailbox.open(id(20 + n), someone(), address).unwrap();
        }
        assert_eq!(
            mailbox.open(id(40), someone(), Address::of("2001:db8:1:f00::1")),
            Err(MailboxError::AddressFull)
        );
        assert_eq!(held(&mailbox), 16);
        // Someone unrelated.
        mailbox
            .open(id(41), someone(), Address::of("2001:db8:2::1"))
            .unwrap();
        mailbox
            .open(id(42), someone(), Address::of("198.51.100.7"))
            .unwrap();
        // IPv4 addresses aren't counted in an IPv6 prefix: they all share the IPv4 range in
        // IPv6 form.
        for n in 0..20 {
            mailbox.open(id(100 + n), someone(), at(n)).unwrap();
        }
    }

    /// One IPv4 /24 holds at most 16 sessions, whichever of its addresses they come from. The
    /// next /24 still gets in.
    #[tokio::test(start_paused = true)]
    async fn an_ipv4_24_holds_only_its_share() {
        let mailbox = Arc::new(Mailbox::default());
        let id = |n: usize| (n as u128).to_be_bytes();
        let mut opened = 0;
        for host in 0..=255 {
            let address = Address::of(&format!("203.0.113.{host}"));
            for k in 0..MAX_SESSIONS_PER_ADDRESS {
                if mailbox.open(id(host * 8 + k), someone(), address).is_ok() {
                    opened += 1;
                }
            }
        }
        assert_eq!(opened, MAX_SESSIONS_PER_V4_24);
        assert_eq!(
            mailbox.open(id(9999), someone(), Address::of("::ffff:203.0.113.200")),
            Err(MailboxError::AddressFull)
        );
        mailbox
            .open(id(10_000), someone(), Address::of("203.0.114.1"))
            .unwrap();
        mailbox
            .open(id(10_001), someone(), Address::of("2001:db8::1"))
            .unwrap();
        assert_eq!(held(&mailbox), MAX_SESSIONS_PER_V4_24 + 2);
    }
}
