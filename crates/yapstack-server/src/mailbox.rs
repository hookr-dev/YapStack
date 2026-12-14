// SPDX-License-Identifier: AGPL-3.0-only
//! The pairing mailbox (CRYPTO_SPEC §15.8): six write-once slots that two devices pass
//! encrypted messages through, for five minutes at most.
//!
//! In memory only, so nothing reaches the database or a backup, and a restart ends every
//! session. Single-process, like the rate limiter and the wakeup hub.
//!
//! The relay can't read the messages and learns nothing from them. What it has to hold is the
//! cost: a stranger who doesn't know a session id stores nothing here, and everything that is
//! stored is bounded by the constants below (about 24 MiB when full).

use std::collections::HashMap;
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
pub const MAX_SESSIONS: usize = 1000;
/// Sessions of one account at the same time, one for each device that shows a code.
pub const MAX_SESSIONS_PER_ACCOUNT: usize = 4;
/// Reads waiting on one session at the same time. Two devices need two.
pub const MAX_WAITING: usize = 8;

pub type SessionId = [u8; 16];

/// The device that opened a session, from its access token.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Opener {
    pub tenant_id: Uuid,
    pub client_id: Uuid,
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
    expires_at: Instant,
    messages: [Option<Arc<[u8]>>; 6],
    /// Dropping it, with the session, wakes every waiting read.
    changed: watch::Sender<()>,
}

#[derive(Default)]
pub struct Mailbox {
    sessions: Mutex<HashMap<SessionId, Session>>,
}

impl Mailbox {
    fn lock(&self) -> MutexGuard<'_, HashMap<SessionId, Session>> {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Open `id` for `opener`, ending the session that device had before.
    ///
    /// # Errors
    /// [`MailboxError::Taken`] if the id is in use, also by this device: a session is never
    /// overwritten, and after a lost reply the device makes a new code. Or one of the limits.
    pub fn open(self: &Arc<Self>, id: SessionId, opener: Opener) -> Result<(), MailboxError> {
        let mut sessions = self.lock();
        if sessions.contains_key(&id) {
            return Err(MailboxError::Taken);
        }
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
        if sessions.len() >= MAX_SESSIONS {
            return Err(MailboxError::Full);
        }
        let expires_at = Instant::now() + SESSION_LIFE;
        sessions.insert(
            id,
            Session {
                opener,
                expires_at,
                messages: Default::default(),
                changed: watch::Sender::new(()),
            },
        );
        self.end_expired_at(expires_at);
        Ok(())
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
        mailbox.open(ID, t).unwrap();
        (mailbox, t)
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
        assert_eq!(mailbox.open(ID, t), Err(MailboxError::Taken));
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
        mailbox.open(ID, t).unwrap();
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
            assert_eq!(mailbox.open(ID, other), Err(MailboxError::Taken));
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
        mailbox.open(id(1), t).unwrap();
        mailbox.open(id(2), t).unwrap();
        assert!(!mailbox.is_open(&id(1)));
        assert_eq!(held(&mailbox), 1);
        // One account.
        let another_device = || Opener {
            client_id: Uuid::new_v4(),
            ..t
        };
        for n in 1..MAX_SESSIONS_PER_ACCOUNT {
            mailbox.open(id(n + 2), another_device()).unwrap();
        }
        assert_eq!(
            mailbox.open(id(99), another_device()),
            Err(MailboxError::AccountFull)
        );
        // Everybody. A device that already has a session can still replace it.
        for n in held(&mailbox)..MAX_SESSIONS {
            mailbox.open(id(n + 100), someone()).unwrap();
        }
        assert_eq!(mailbox.open(id(99), someone()), Err(MailboxError::Full));
        mailbox.open(id(98), t).unwrap();
        assert_eq!(held(&mailbox), MAX_SESSIONS);
        // At worst this lasts until they expire.
        tokio::time::sleep(SESSION_LIFE).await;
        settle().await;
        assert_eq!(held(&mailbox), 0);
        mailbox.open(id(1), someone()).unwrap();
    }
}
