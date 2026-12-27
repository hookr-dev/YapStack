//! When each sample was captured, on the clock the OS stamps every stream with.
//!
//! Positions in a ring buffer count samples of that buffer only, so a mic
//! position says nothing about a system-audio position. Both streams' times come
//! from one clock (host time on macOS, the performance counter on Windows), so a
//! [`CaptureTimeLog`] per buffer lets [`matching_stretch`] go from one to the
//! other.

use std::ops::Range;
use std::sync::atomic::{fence, AtomicU64, Ordering};
use std::time::Duration;

/// How far a delivery's time may be from where the previous ones put it before
/// it counts as a break: above timestamp jitter, below one lost callback at
/// default buffer sizes (about 10 ms).
const TOLERANCE_NANOS: u64 = 5_000_000;
/// Steady audio gets an anchor this often. Clock drift between two anchors is
/// negligible (25 us at 100 ppm).
const ANCHORS_PER_SECOND: u64 = 4;
/// Room for breaks beyond the regular anchors.
const SPARE_ANCHORS: usize = 256;

const NANOS_PER_SECOND: u64 = 1_000_000_000;

/// A sample position and the capture time of the sample there, in nanoseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Point {
    pos: u64,
    time: u64,
}

/// One entry of the log. A plain anchor continues the run before it; one with
/// `starts_run` follows a break.
#[derive(Debug, Clone, Copy)]
struct Anchor {
    at: Point,
    starts_run: bool,
    /// Largest timing error seen since the previous anchor.
    wobble: u64,
    /// Where the previous run ended. Only meaningful with `starts_run`.
    previous_end: u64,
}

/// A seqlock per slot: `version` is odd while the slot is being written, and
/// names the entry it holds otherwise.
#[derive(Default)]
struct Slot {
    version: AtomicU64,
    pos: AtomicU64,
    time: AtomicU64,
    wobble: AtomicU64,
    /// `previous_end + 1` for an anchor that starts a run, else 0.
    run_start: AtomicU64,
}

/// The newest anchors of one ring buffer, written by its audio callback without
/// locks or allocation, and readable from any thread meanwhile.
pub(crate) struct CaptureTimeLog {
    slots: Box<[Slot]>,
    written: AtomicU64,
    /// End of the newest audio whose capture time is known.
    known_until: AtomicU64,
    /// Largest timing error since the newest anchor.
    wobble: AtomicU64,
    sample_rate: u32,
    channels: u16,
}

impl CaptureTimeLog {
    /// Keeps steady audio's times for as long as a buffer of `capacity` samples
    /// keeps the audio.
    pub fn new(capacity: usize, sample_rate: u32, channels: u16) -> Self {
        let seconds = capacity / (sample_rate as usize * channels as usize) + 1;
        let slots = seconds * ANCHORS_PER_SECOND as usize + SPARE_ANCHORS;
        Self {
            slots: std::iter::repeat_with(Slot::default).take(slots).collect(),
            written: AtomicU64::new(0),
            known_until: AtomicU64::new(0),
            wobble: AtomicU64::new(0),
            sample_rate,
            channels,
        }
    }

    fn samples_per_second(&self) -> u64 {
        self.sample_rate as u64 * self.channels as u64
    }

    /// How far `later` is from where the nominal rate puts it, counting from
    /// `earlier`.
    fn deviation(&self, earlier: Point, later: Point) -> u64 {
        let elapsed = scale(
            later.pos - earlier.pos,
            NANOS_PER_SECOND,
            self.samples_per_second(),
        );
        (earlier.time + elapsed).abs_diff(later.time)
    }

    fn push(&self, at: Point, starts_run: bool, wobble: u64) {
        let index = self.written.load(Ordering::Relaxed);
        let slot = &self.slots[index as usize % self.slots.len()];
        slot.version.store(2 * index + 1, Ordering::Relaxed);
        fence(Ordering::Release);
        slot.pos.store(at.pos, Ordering::Relaxed);
        slot.time.store(at.time, Ordering::Relaxed);
        slot.wobble.store(wobble, Ordering::Relaxed);
        let run_start = if starts_run {
            self.known_until.load(Ordering::Relaxed) + 1
        } else {
            0
        };
        slot.run_start.store(run_start, Ordering::Relaxed);
        slot.version.store(2 * index + 2, Ordering::Release);
        self.written.store(index + 1, Ordering::Release);
    }

    fn read(&self, index: u64) -> Option<Anchor> {
        let slot = &self.slots[index as usize % self.slots.len()];
        if slot.version.load(Ordering::Acquire) != 2 * index + 2 {
            return None;
        }
        let at = Point {
            pos: slot.pos.load(Ordering::Relaxed),
            time: slot.time.load(Ordering::Relaxed),
        };
        let wobble = slot.wobble.load(Ordering::Relaxed);
        let run_start = slot.run_start.load(Ordering::Relaxed);
        fence(Ordering::Acquire);
        (slot.version.load(Ordering::Relaxed) == 2 * index + 2).then_some(Anchor {
            at,
            starts_run: run_start > 0,
            wobble,
            previous_end: run_start.saturating_sub(1),
        })
    }

    /// `held` gives the range of positions whose audio the buffer still has.
    /// It is asked last, so it is never behind the times.
    pub fn snapshot(&self, held: impl FnOnce() -> Range<usize>) -> CaptureTimes {
        // Before the anchors: one added meanwhile then only makes the newest
        // run look shorter, never longer.
        let known_until = self.known_until.load(Ordering::Acquire);
        let wobble = self.wobble.load(Ordering::Relaxed);
        let written = self.written.load(Ordering::Acquire);
        let oldest = written.saturating_sub(self.slots.len() as u64);
        let mut runs: Vec<Run> = Vec::new();
        for index in oldest..written {
            let Some(anchor) = self.read(index) else {
                // The callback reused the slot, so everything before is gone.
                runs.clear();
                continue;
            };
            match runs.last_mut() {
                Some(run) if !anchor.starts_run => run.anchors.push(anchor),
                last => {
                    if let Some(run) = last {
                        run.close(anchor.previous_end, anchor.wobble);
                    }
                    runs.push(Run {
                        end: anchor.at.pos,
                        anchors: vec![anchor],
                        tail_wobble: 0,
                    });
                }
            }
        }
        if let Some(run) = runs.last_mut() {
            run.close(known_until, wobble);
        }
        let held = held();
        CaptureTimes {
            runs,
            sample_rate: self.sample_rate,
            channels: self.channels,
            held: held.start as u64..held.end as u64,
        }
    }
}

/// Decides what goes in the log. One stream's callback owns it, so a restarted
/// stream begins with a fresh one and never continues the old stream's run.
#[derive(Default)]
pub(crate) struct CaptureClock {
    /// Newest anchor of the current run, and the largest error since.
    run: Option<(Point, u64)>,
    /// A delivery that didn't fit the run. It starts a new one if the next
    /// delivery fits it; otherwise it was a single wrong timestamp.
    candidate: Option<Point>,
    next_pos: u64,
}

impl CaptureClock {
    /// Records that the `len` samples written at `pos` started at `time`
    /// nanoseconds, or at an unknown time.
    pub fn delivered(&mut self, log: &CaptureTimeLog, pos: usize, len: usize, time: Option<u64>) {
        if len == 0 {
            return;
        }
        let pos = pos as u64;
        // Something else, such as filled silence, was written in between.
        if pos != self.next_pos {
            self.run = None;
            self.candidate = None;
        }
        self.next_pos = pos + len as u64;
        let Some(time) = time else {
            return;
        };
        let here = Point { pos, time };

        let wobble = if let Some((anchor, wobble)) = self
            .run
            .filter(|(anchor, _)| log.deviation(*anchor, here) <= TOLERANCE_NANOS)
        {
            let wobble = wobble.max(log.deviation(anchor, here));
            if pos - anchor.pos >= log.samples_per_second() / ANCHORS_PER_SECOND {
                log.push(here, false, wobble);
                self.run = Some((here, 0));
                0
            } else {
                self.run = Some((anchor, wobble));
                wobble
            }
        } else if let Some(first) = self
            .candidate
            .filter(|first| log.deviation(*first, here) <= TOLERANCE_NANOS)
        {
            log.push(first, true, log.wobble.load(Ordering::Relaxed));
            let wobble = log.deviation(first, here);
            self.run = Some((first, wobble));
            wobble
        } else {
            self.candidate = Some(here);
            return;
        };
        self.candidate = None;
        log.wobble.store(wobble, Ordering::Relaxed);
        log.known_until.store(self.next_pos, Ordering::Release);
    }
}

/// Audio captured without a break: positions map onto times in straight lines
/// between anchors, whatever the device's real rate.
#[derive(Debug, Clone)]
struct Run {
    anchors: Vec<Anchor>,
    end: u64,
    /// Largest timing error after the last anchor.
    tail_wobble: u64,
}

impl Run {
    fn close(&mut self, end: u64, wobble: u64) {
        self.end = end.max(self.last().at.pos);
        self.tail_wobble = wobble;
    }

    fn last(&self) -> &Anchor {
        self.anchors.last().expect("a run has an anchor")
    }

    fn start(&self) -> Point {
        self.anchors[0].at
    }

    /// The line covering the anchor at `index` and what follows it, as
    /// `(from, samples, nanoseconds)`.
    fn line(&self, index: usize, samples_per_second: u64) -> (Point, u64, u64) {
        let from = self.anchors[index].at;
        match self.anchors.get(index + 1) {
            Some(next) => (from, next.at.pos - from.pos, next.at.time - from.time),
            None => (from, samples_per_second, NANOS_PER_SECOND),
        }
    }

    fn time_at(&self, pos: u64, samples_per_second: u64) -> u64 {
        let after = self.anchors.partition_point(|a| a.at.pos <= pos);
        let (from, samples, nanos) = self.line(after.saturating_sub(1), samples_per_second);
        from.time + scale(pos - from.pos, nanos, samples)
    }

    fn position_at(&self, time: u64, samples_per_second: u64) -> u64 {
        let after = self.anchors.partition_point(|a| a.at.time <= time);
        let (from, samples, nanos) = self.line(after.saturating_sub(1), samples_per_second);
        from.pos + scale(time - from.time, samples, nanos)
    }

    /// Largest timing error seen around any audio in `range`.
    fn wobble(&self, range: &Range<u64>) -> u64 {
        let later = self
            .anchors
            .windows(2)
            .filter(|pair| pair[0].at.pos < range.end && pair[1].at.pos > range.start)
            .map(|pair| pair[1].wobble);
        let tail = (range.end > self.last().at.pos).then_some(self.tail_wobble);
        later.chain(tail).max().unwrap_or(0)
    }
}

/// A copy of what is known about one buffer's capture times. Positions belong to
/// that buffer: after a device change that replaces it, ask the new one.
#[derive(Debug, Clone)]
pub struct CaptureTimes {
    runs: Vec<Run>,
    sample_rate: u32,
    channels: u16,
    held: Range<u64>,
}

impl CaptureTimes {
    fn samples_per_second(&self) -> u64 {
        self.sample_rate as u64 * self.channels as u64
    }

    fn frame(&self) -> Duration {
        Duration::from_nanos(NANOS_PER_SECOND / self.sample_rate as u64)
    }
}

/// Where one track holds what was captured during a stretch of the other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedStretch {
    /// Interleaved sample positions, on whole frames.
    pub range: Range<usize>,
    /// How far off either end may be, from the timestamps' own jitter. It can't
    /// include a delay the device doesn't report, which
    /// [`crate::echo_estimate::check_for_echo`] measures instead.
    pub uncertainty: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NoMatch {
    /// No usable time for part of the stretch, in one track or the other: not
    /// captured yet, no longer held, never captured (Windows loopback while
    /// nothing plays), or its timestamps made no sense.
    #[error("no capture times for this stretch")]
    NoTimes,
    /// Audio stopped or jumped in time within the stretch. A shorter stretch on
    /// one side of the break may still match.
    #[error("capture was interrupted during this stretch")]
    Interrupted,
}

/// Finds what `to` captured while `from` captured `range`.
pub fn matching_stretch(
    from: &CaptureTimes,
    range: Range<usize>,
    to: &CaptureTimes,
) -> Result<MatchedStretch, NoMatch> {
    let range = range.start as u64..range.end as u64;
    if range.is_empty() || !contains(&from.held, &range) {
        return Err(NoMatch::NoTimes);
    }
    let from_rate = from.samples_per_second();
    let run = the_run_holding(&from.runs, &range, |run| run.start().pos..run.end)?;
    let times = run.time_at(range.start, from_rate)..run.time_at(range.end, from_rate);

    let to_rate = to.samples_per_second();
    let to_run = the_run_holding(&to.runs, &times, |run| {
        run.start().time..run.time_at(run.end, to_rate)
    })?;
    let channels = to.channels as u64;
    let position = |time| {
        let pos = to_run.position_at(time, to_rate);
        ((pos + channels / 2) / channels * channels).min(to_run.end)
    };
    let matched = position(times.start)..position(times.end);
    if !contains(&to.held, &matched) {
        return Err(NoMatch::NoTimes);
    }
    let wobble = Duration::from_nanos(run.wobble(&range) + to_run.wobble(&matched));
    Ok(MatchedStretch {
        range: matched.start as usize..matched.end as usize,
        uncertainty: wobble + from.frame() + to.frame(),
    })
}

fn contains(outer: &Range<u64>, inner: &Range<u64>) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

/// The run whose `span` contains all of `wanted`, if no other run has a claim to
/// any of it.
fn the_run_holding<'a>(
    runs: &'a [Run],
    wanted: &Range<u64>,
    span: impl Fn(&Run) -> Range<u64>,
) -> Result<&'a Run, NoMatch> {
    let mut touching = runs.iter().enumerate().filter(|(_, run)| {
        let span = span(run);
        span.start < wanted.end && wanted.start < span.end
    });
    let (index, run) = touching.next().ok_or(NoMatch::NoTimes)?;
    if touching.next().is_some() {
        return Err(NoMatch::Interrupted);
    }
    let span = span(run);
    if contains(&span, wanted) {
        return Ok(run);
    }
    let into_break_before = wanted.start < span.start && index > 0;
    let into_break_after = span.end < wanted.end && index + 1 < runs.len();
    Err(if into_break_before || into_break_after {
        NoMatch::Interrupted
    } else {
        NoMatch::NoTimes
    })
}

/// `value * numerator / denominator`, rounded, without overflow.
fn scale(value: u64, numerator: u64, denominator: u64) -> u64 {
    let denominator = denominator.max(1) as u128;
    ((value as u128 * numerator as u128 + denominator / 2) / denominator) as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ring_buffer::AudioRingBuffer;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    const MS: u64 = 1_000_000;
    const SECOND: u64 = NANOS_PER_SECOND;
    /// Any moment well after the clock started.
    const T0: u64 = 5_000 * SECOND;

    /// A capture stream whose true timing is known. Time only passes when a
    /// test says so.
    struct Stream {
        buffer: Arc<AudioRingBuffer>,
        clock: CaptureClock,
        /// Frames per second the device really delivers.
        true_rate: f64,
        frames_per_callback: usize,
        /// True time of the next frame.
        now: f64,
        /// Error added to each timestamp, by turns.
        jitter: Vec<f64>,
        delivered: usize,
        /// First position and its true time, for each unbroken stretch.
        truth: Vec<(usize, f64)>,
    }

    impl Stream {
        fn new(rate: u32, channels: u16, ppm: f64, start: u64) -> Self {
            Self::with_history(30.0, rate, channels, ppm, start)
        }

        fn with_history(seconds: f32, rate: u32, channels: u16, ppm: f64, start: u64) -> Self {
            Self::onto(
                Arc::new(AudioRingBuffer::with_duration(seconds, rate, channels)),
                ppm,
                start,
            )
        }

        fn onto(buffer: Arc<AudioRingBuffer>, ppm: f64, start: u64) -> Self {
            Self {
                true_rate: buffer.sample_rate() as f64 * (1.0 + ppm / 1e6),
                frames_per_callback: buffer.sample_rate() as usize / 100,
                now: start as f64,
                jitter: vec![0.0],
                delivered: 0,
                truth: vec![(buffer.samples_written(), start as f64)],
                clock: CaptureClock::default(),
                buffer,
            }
        }

        fn channels(&self) -> usize {
            self.buffer.channels() as usize
        }

        fn deliver_stamped(&mut self, stamp: impl FnOnce(u64) -> Option<u64>) {
            let len = self.frames_per_callback * self.channels();
            let pos = self.buffer.write(&vec![0.1; len]);
            let jitter = self.jitter[self.delivered % self.jitter.len()];
            let time = stamp((self.now + jitter) as u64);
            self.clock
                .delivered(self.buffer.capture_time_log(), pos, len, time);
            self.delivered += 1;
            self.now += self.frames_per_callback as f64 / self.true_rate * SECOND as f64;
        }

        fn run_until(&mut self, time: u64) {
            while self.now < time as f64 {
                self.deliver_stamped(Some);
            }
        }

        /// Nothing is delivered for this long.
        fn stall(&mut self, nanos: u64) {
            self.now += nanos as f64;
            self.truth.push((self.buffer.samples_written(), self.now));
        }

        fn true_time(&self, pos: usize) -> f64 {
            let index = self.truth.partition_point(|(start, _)| *start <= pos) - 1;
            let (start, time) = self.truth[index];
            time + ((pos - start) / self.channels()) as f64 / self.true_rate * SECOND as f64
        }

        /// The position captured at `time`, in the newest unbroken stretch.
        fn position(&self, time: u64) -> usize {
            let (start, began) = *self.truth.last().unwrap();
            let frames = (time as f64 - began) / SECOND as f64 * self.true_rate;
            start + frames as usize * self.channels()
        }

        fn stretch(&self, from: u64, to: u64) -> Range<usize> {
            self.position(from)..self.position(to)
        }
    }

    fn find(from: &Stream, range: Range<usize>, to: &Stream) -> Result<MatchedStretch, NoMatch> {
        matching_stretch(
            &from.buffer.capture_times(),
            range,
            &to.buffer.capture_times(),
        )
    }

    /// Matches `range`, checks both ends against the truth and the claimed
    /// uncertainty, and returns the larger error in microseconds.
    fn error_us(from: &Stream, range: Range<usize>, to: &Stream) -> f64 {
        let matched = find(from, range.clone(), to).expect("a match");
        assert_eq!(matched.range.start % to.channels(), 0);
        assert_eq!(matched.range.end % to.channels(), 0);
        let error = [
            (range.start, matched.range.start),
            (range.end, matched.range.end),
        ]
        .map(|(a, b)| (from.true_time(a) - to.true_time(b)).abs())
        .into_iter()
        .fold(0.0, f64::max);
        assert!(
            error <= matched.uncertainty.as_nanos() as f64,
            "off by {error} ns, claimed {:?}",
            matched.uncertainty
        );
        error / 1e3
    }

    #[test]
    fn streams_that_start_apart_line_up_at_any_offset_and_rate() {
        let mut worst = 0.0f64;
        for offset_ms in (-200i64..=500).step_by(50) {
            for (mic_rate, system_rate) in [(48_000, 48_000), (44_100, 48_000), (48_000, 44_100)] {
                let mut mic = Stream::new(mic_rate, 1, 0.0, T0);
                let start = T0.saturating_add_signed(offset_ms * MS as i64);
                let mut system = Stream::new(system_rate, 2, 0.0, start);
                mic.run_until(T0 + 10 * SECOND);
                system.run_until(T0 + 10 * SECOND);
                let range = mic.stretch(T0 + 2 * SECOND, T0 + 7 * SECOND);
                worst = worst.max(error_us(&mic, range, &system));
                let range = system.stretch(T0 + 2 * SECOND, T0 + 7 * SECOND);
                worst = worst.max(error_us(&system, range, &mic));
            }
        }
        println!("worst error at any offset and rate: {worst:.1} us");
        assert!(worst < 15.0, "off by {worst} us");
    }

    #[test]
    fn clocks_that_drift_for_an_hour_stay_lined_up() {
        /// Times of a mono stream, without the audio.
        fn hour(rate: u32, ppm: f64, start: f64) -> (CaptureTimes, impl Fn(usize) -> f64) {
            let log = CaptureTimeLog::new(300 * rate as usize, rate, 1);
            let mut clock = CaptureClock::default();
            let nanos_per_frame = SECOND as f64 / (rate as f64 * (1.0 + ppm / 1e6));
            let time_at = move |pos: usize| start + pos as f64 * nanos_per_frame;
            let end = rate as usize * 3_600;
            for pos in (0..end).step_by(512) {
                clock.delivered(&log, pos, 512, Some(time_at(pos) as u64));
            }
            (log.snapshot(|| end - 300 * rate as usize..end), time_at)
        }
        let mut worst = 0.0f64;
        for ppm in [10.0, 50.0, 100.0] {
            let (mic, mic_time) = hour(44_100, ppm, T0 as f64);
            let (system, system_time) = hour(48_000, -ppm, (T0 + 130 * MS) as f64);
            for before_end in (10..290).step_by(20) {
                let start = (3_600 - before_end) * 44_100;
                let range = start..start + 5 * 44_100;
                let matched = matching_stretch(&mic, range.clone(), &system).unwrap();
                for (a, b) in [
                    (range.start, matched.range.start),
                    (range.end, matched.range.end),
                ] {
                    worst = worst.max((mic_time(a) - system_time(b)).abs() / 1e3);
                }
            }
        }
        println!("worst error after an hour of drift: {worst:.1} us");
        assert!(worst < 50.0, "off by {worst} us");
    }

    #[test]
    fn jittery_timestamps_widen_the_uncertainty_and_break_nothing() {
        let mut mic = Stream::new(48_000, 1, 40.0, T0);
        let mut system = Stream::new(48_000, 2, -40.0, T0 + 70 * MS);
        mic.jitter = vec![0.0, 0.9e6, -1.1e6, 0.4e6, -0.2e6, 1.0e6, -0.7e6];
        system.jitter = vec![0.3e6, -0.8e6, 0.0, 0.6e6, -0.5e6];
        mic.run_until(T0 + 25 * SECOND);
        system.run_until(T0 + 25 * SECOND);
        let mut worst = 0.0f64;
        for start in 1..20 {
            let range = mic.stretch(T0 + start * SECOND, T0 + (start + 4) * SECOND);
            let uncertainty = find(&mic, range.clone(), &system).unwrap().uncertainty;
            assert!(uncertainty < Duration::from_millis(5), "{uncertainty:?}");
            worst = worst.max(error_us(&mic, range, &system));
        }
        println!("worst error with 1 ms of jitter: {worst:.1} us");
    }

    #[test]
    fn lost_callbacks_break_a_stretch_and_shift_nothing_after_it() {
        // One lost callback, and two seconds of them.
        for lost in [10 * MS, 2 * SECOND] {
            let mut mic = Stream::new(48_000, 1, 0.0, T0);
            let mut system = Stream::new(48_000, 2, 0.0, T0);
            mic.run_until(T0 + 20 * SECOND);
            system.run_until(T0 + 5 * SECOND);
            let before = system.stretch(T0 + SECOND, T0 + 4 * SECOND);
            let across = system.position(T0 + 4 * SECOND);
            system.stall(lost);
            system.run_until(T0 + 20 * SECOND);

            assert!(error_us(&system, before, &mic) < 15.0);
            let after = system.stretch(T0 + 8 * SECOND, T0 + 12 * SECOND);
            assert!(error_us(&system, after.clone(), &mic) < 15.0);
            assert_eq!(
                find(&system, across..after.end, &mic),
                Err(NoMatch::Interrupted)
            );
            let mic_across = mic.stretch(T0 + 4 * SECOND, T0 + 12 * SECOND);
            assert_eq!(find(&mic, mic_across, &system), Err(NoMatch::Interrupted));
        }
    }

    #[test]
    fn a_restart_onto_the_same_buffer_starts_afresh() {
        let mut mic = Stream::new(48_000, 1, 0.0, T0);
        let mut system = Stream::new(48_000, 2, 0.0, T0);
        mic.run_until(T0 + 4 * SECOND);
        system.run_until(T0 + 20 * SECOND);
        let across = mic.position(T0 + 3 * SECOND);
        mic.buffer.mark_stream_restart();
        let mut mic = Stream::onto(Arc::clone(&mic.buffer), 80.0, T0 + 5 * SECOND);
        mic.run_until(T0 + 20 * SECOND);

        let after = mic.stretch(T0 + 7 * SECOND, T0 + 15 * SECOND);
        assert!(error_us(&mic, after.clone(), &system) < 20.0);
        assert_eq!(
            find(&mic, across..after.end, &system),
            Err(NoMatch::Interrupted)
        );
    }

    #[test]
    fn a_device_with_another_format_lines_up_from_its_new_buffer() {
        let mut system = Stream::new(48_000, 2, 0.0, T0);
        system.run_until(T0 + 20 * SECOND);
        let mut wired = Stream::new(48_000, 1, 0.0, T0);
        wired.run_until(T0 + 6 * SECOND);
        let mut headset = Stream::new(24_000, 1, 60.0, T0 + 7 * SECOND);
        headset.run_until(T0 + 20 * SECOND);

        let old = wired.stretch(T0 + SECOND, T0 + 5 * SECOND);
        assert!(error_us(&wired, old, &system) < 15.0);
        let new = headset.stretch(T0 + 9 * SECOND, T0 + 15 * SECOND);
        assert!(error_us(&headset, new, &system) < 45.0);
        // The system track heard the swap; the new mic didn't.
        let during = system.stretch(T0 + 6 * SECOND, T0 + 8 * SECOND);
        assert_eq!(find(&system, during, &headset), Err(NoMatch::NoTimes));
    }

    #[test]
    fn overwritten_audio_has_no_match_and_newer_audio_does() {
        let mut mic = Stream::with_history(60.0, 48_000, 1, 0.0, T0);
        let mut system = Stream::with_history(5.0, 44_100, 2, 0.0, T0);
        mic.run_until(T0 + 33 * SECOND);
        system.run_until(T0 + 33 * SECOND);
        let old = mic.stretch(T0 + 10 * SECOND, T0 + 12 * SECOND);
        assert_eq!(find(&mic, old, &system), Err(NoMatch::NoTimes));
        let old = system.stretch(T0 + 10 * SECOND, T0 + 12 * SECOND);
        assert_eq!(find(&system, old, &mic), Err(NoMatch::NoTimes));
        let recent = mic.stretch(T0 + 29 * SECOND, T0 + 32 * SECOND);
        assert!(error_us(&mic, recent, &system) < 15.0);
    }

    #[test]
    fn a_stream_that_keeps_breaking_uses_no_more_room() {
        let mut mic = Stream::with_history(10.0, 8_000, 1, 0.0, T0);
        let mut system = Stream::with_history(10.0, 8_000, 1, 0.0, T0);
        for _ in 0..1_000 {
            system.run_until(system.now as u64 + 30 * MS);
            system.stall(20 * MS);
        }
        let settled = system.now as u64;
        system.run_until(settled + 5 * SECOND);
        mic.run_until(settled + 5 * SECOND);
        let slots = system.buffer.capture_time_log().slots.len();
        assert!(system.buffer.capture_times().runs.len() <= slots);
        let recent = mic.stretch(settled + SECOND, settled + 4 * SECOND);
        // One frame at 8 kHz is 125 us.
        assert!(error_us(&mic, recent, &system) < 126.0);
    }

    #[test]
    fn silence_filled_in_for_a_loopback_stream_has_no_capture_time() {
        let mut mic = Stream::new(48_000, 1, 0.0, T0);
        let mut system = Stream::new(48_000, 2, 0.0, T0);
        let now = Arc::new(AtomicU64::new(T0));
        let fill_clock = Arc::clone(&now);
        system.buffer.start_silence_fill(move || {
            Duration::from_nanos(fill_clock.load(Ordering::Relaxed) - T0)
        });
        let play = |system: &mut Stream, until: u64| {
            while system.now < until as f64 {
                now.store(system.now as u64 + 10 * MS, Ordering::Relaxed);
                let len = system.frames_per_callback * 2;
                system
                    .buffer
                    .begin_delivery(len, Some(Duration::from_millis(10)));
                system.deliver_stamped(Some);
            }
        };
        play(&mut system, T0 + 5 * SECOND);
        // Read while the silence is still going on.
        now.store(T0 + 8 * SECOND, Ordering::Relaxed);
        mic.run_until(T0 + 20 * SECOND);
        let before = mic.stretch(T0 + SECOND, T0 + 4 * SECOND);
        let silent = mic.stretch(T0 + 6 * SECOND, T0 + 7 * SECOND);
        assert!(error_us(&mic, before.clone(), &system) < 15.0);
        assert_eq!(
            find(&mic, silent.clone(), &system),
            Err(NoMatch::NoTimes),
            "still silent"
        );

        system.now = (T0 + 9 * SECOND) as f64;
        system.truth.push((9 * 48_000 * 2, system.now));
        play(&mut system, T0 + 20 * SECOND);
        let after = mic.stretch(T0 + 11 * SECOND, T0 + 15 * SECOND);
        assert!(error_us(&mic, before.clone(), &system) < 15.0);
        assert!(error_us(&mic, after.clone(), &system) < 15.0);
        assert_eq!(find(&mic, silent, &system), Err(NoMatch::NoTimes));
        assert_eq!(
            find(&mic, before.start..after.end, &system),
            Err(NoMatch::Interrupted)
        );
    }

    #[test]
    fn a_clock_that_ran_on_through_sleep_breaks_both_tracks() {
        let mut mic = Stream::new(48_000, 1, 0.0, T0);
        let mut system = Stream::new(44_100, 2, 0.0, T0 + 40 * MS);
        for stream in [&mut mic, &mut system] {
            stream.run_until(T0 + 5 * SECOND);
            stream.stall(3_600 * SECOND);
            stream.run_until(T0 + 3_620 * SECOND);
        }
        let after = mic.stretch(T0 + 3_610 * SECOND, T0 + 3_615 * SECOND);
        let slept = mic.position(T0 + 3_606 * SECOND) - 3 * 48_000..after.end;
        assert!(error_us(&mic, after, &system) < 15.0);
        assert_eq!(find(&mic, slept, &system), Err(NoMatch::Interrupted));
    }

    #[test]
    fn single_wrong_timestamps_are_ignored() {
        let mut mic = Stream::new(48_000, 1, 0.0, T0);
        let mut system = Stream::new(48_000, 2, 0.0, T0);
        system.run_until(T0 + 10 * SECOND);
        let mut count = 0;
        while mic.now < (T0 + 10 * SECOND) as f64 {
            count += 1;
            mic.deliver_stamped(|time| match count % 40 {
                7 => Some(time + 400 * MS),
                21 => Some(time - 3_000 * SECOND),
                33 => None,
                _ => Some(time),
            });
        }
        let range = mic.stretch(T0 + SECOND, T0 + 9 * SECOND);
        assert!(error_us(&mic, range, &system) < 15.0);
        assert_eq!(mic.buffer.capture_times().runs.len(), 1);
    }

    #[test]
    fn timestamps_that_never_make_sense_give_no_match() {
        let mut system = Stream::new(48_000, 2, 0.0, T0);
        system.run_until(T0 + 10 * SECOND);
        let mut none = Stream::new(48_000, 1, 0.0, T0);
        let mut wild = Stream::new(48_000, 1, 0.0, T0);
        let mut noise = 1u64;
        while none.now < (T0 + 10 * SECOND) as f64 {
            none.deliver_stamped(|_| None);
            wild.deliver_stamped(|_| {
                noise = noise
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                Some(noise >> 24)
            });
        }
        for mic in [none, wild] {
            let range = mic.stretch(T0 + SECOND, T0 + 9 * SECOND);
            assert_eq!(find(&mic, range.clone(), &system), Err(NoMatch::NoTimes));
            assert_eq!(find(&system, range, &mic), Err(NoMatch::NoTimes));
        }
    }

    #[test]
    fn audio_the_other_stream_has_not_delivered_yet_has_no_match_until_it_has() {
        let mut mic = Stream::new(48_000, 1, 0.0, T0);
        let mut system = Stream::new(48_000, 2, 0.0, T0);
        mic.run_until(T0 + 5 * SECOND);
        system.run_until(T0 + 4 * SECOND);
        let range = mic.stretch(T0 + 3 * SECOND, T0 + 5 * SECOND);
        assert_eq!(find(&mic, range.clone(), &system), Err(NoMatch::NoTimes));
        assert_eq!(
            find(&mic, range.start..range.start, &system),
            Err(NoMatch::NoTimes)
        );
        system.run_until(T0 + 5 * SECOND);
        assert!(error_us(&mic, range, &system) < 15.0);
    }

    /// Every match a reader gets while the callback keeps reusing slots must be
    /// right: a torn entry would pair one position with another's time.
    #[test]
    fn reading_while_the_callback_writes_never_mixes_entries() {
        let log = Arc::new(CaptureTimeLog::new(1_000, 1_000, 1));
        let done = Arc::new(AtomicBool::new(false));
        let reader = {
            let (log, done) = (Arc::clone(&log), Arc::clone(&done));
            std::thread::spawn(move || loop {
                let last = done.load(Ordering::Acquire);
                for run in log.snapshot(|| 0..usize::MAX).runs {
                    for anchor in run.anchors {
                        let slip = anchor.at.pos / 1_000 * 20 * MS;
                        assert_eq!(anchor.at.time, T0 + anchor.at.pos * MS + slip);
                    }
                }
                if last {
                    return;
                }
            })
        };
        let mut clock = CaptureClock::default();
        for pos in (0..2_000_000).step_by(250) {
            // A break every second, so runs start and end throughout.
            let time = T0 + pos * MS + pos / 1_000 * 20 * MS;
            clock.delivered(&log, pos as usize, 250, Some(time));
        }
        done.store(true, Ordering::Release);
        reader.join().unwrap();
    }

    #[test]
    #[ignore] // Timing, for a person to read; run with --release --nocapture
    fn cost_per_callback() {
        const CALLS: usize = 2_000_000;
        const FRAMES: usize = 480;
        let buffer = AudioRingBuffer::with_duration(300.0, 48_000, 2);
        let data = vec![0.1f32; FRAMES * 2];
        let started = std::time::Instant::now();
        for _ in 0..CALLS / 20 {
            std::hint::black_box(buffer.write(std::hint::black_box(&data)));
        }
        let write = started.elapsed().as_nanos() as f64 / (CALLS / 20) as f64;

        let mut clock = CaptureClock::default();
        let started = std::time::Instant::now();
        for call in 0..CALLS {
            let time = Some(T0 + call as u64 * 10 * MS);
            let pos = std::hint::black_box(call * FRAMES * 2);
            clock.delivered(buffer.capture_time_log(), pos, FRAMES * 2, time);
        }
        let record = started.elapsed().as_nanos() as f64 / CALLS as f64;
        println!("copying 10 ms of stereo audio: {write:.0} ns; its capture time: {record:.1} ns");
    }

    /// Prints what the real devices report: timings only, never audio. Play
    /// something through the speakers while it runs.
    #[test]
    #[ignore] // Requires a microphone, system audio and their permissions
    fn report_real_capture_times() {
        use crate::echo_estimate::check_for_echo;
        use yapstack_common::audio::deinterleave_to_mono;

        let mut manager = crate::AudioManager::new();
        manager.start_all(None).expect("both streams start");
        for _ in 0..4 {
            std::thread::sleep(Duration::from_secs(8));
            let mic = Arc::clone(manager.mic_buffer().expect("a mic buffer"));
            let system = Arc::clone(manager.system_buffer().expect("a system buffer"));
            for (name, buffer) in [("mic", &mic), ("system", &system)] {
                let times = buffer.capture_times();
                let rate = times.samples_per_second();
                println!(
                    "{name}: {} Hz, {} runs",
                    times.sample_rate,
                    times.runs.len()
                );
                for run in &times.runs {
                    let (first, last) = (run.start(), run.last().at);
                    let nanos = (last.time - first.time).max(1);
                    let measured = (last.pos - first.pos) as f64 / nanos as f64 * 1e9;
                    println!(
                        "  from {} for {:.2} s, {:+.0} ppm, worst jitter {} us",
                        first.time,
                        (run.end - first.pos) as f64 / rate as f64,
                        (measured / rate as f64 - 1.0) * 1e6,
                        run.wobble(&(first.pos..run.end)) / 1_000,
                    );
                }
            }
            let per_second = mic.sample_rate() as usize * mic.channels() as usize;
            let end = mic.samples_written().saturating_sub(per_second);
            let range = end.saturating_sub(6 * per_second)..end;
            match matching_stretch(&mic.capture_times(), range.clone(), &system.capture_times()) {
                Err(why) => println!("last 6 s: {why}"),
                Ok(matched) => {
                    let heard = mic.snapshot_range(range.start, range.end).samples;
                    let played = system
                        .snapshot_range(matched.range.start, matched.range.end)
                        .samples;
                    println!(
                        "last 6 s: matched within {:?}; {:?}",
                        matched.uncertainty,
                        check_for_echo(
                            &deinterleave_to_mono(&heard, mic.channels()),
                            mic.sample_rate(),
                            &deinterleave_to_mono(&played, system.channels()),
                        )
                    );
                }
            }
        }
        manager.stop_all().expect("both streams stop");
    }
}
