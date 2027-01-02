//! Counting what an evaluation uses, so that it stays within the limits
//! of the query it belongs to.
//!
//! The formal semantics is easy to make expensive: `occurs` and `ftnot`
//! write out every way to match with everything that must not occur, a
//! long phrase is compared at every word of the text, and the text is
//! cut into words that are each kept. So the evaluation says how much
//! work it does and how much memory it holds, and the host, which knows
//! the query's time and memory limits, can stop it ([`Limits`]).

use std::cell::Cell;

use super::{AllMatches, Match, R, StringMatch, XqftError};

/// The host stopped the evaluation. Why is the host's to know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stopped;

/// The limits an evaluation runs under.
pub trait Limits {
    /// Asked again and again while the evaluation works, at least every
    /// millisecond or so.
    ///
    /// # Errors
    /// [`Stopped`] if the evaluation should stop, as when its time is up.
    fn check(&self) -> Result<(), Stopped>;

    /// The evaluation now holds about `bytes` of memory in all, more or
    /// fewer than before. Told before it takes more.
    ///
    /// # Errors
    /// [`Stopped`] if that is more than it may hold.
    fn hold(&self, bytes: usize) -> Result<(), Stopped>;
}

/// The work after which [`Limits::check`] is asked. A unit is about the
/// work of comparing two words.
const CHECK_EVERY: usize = 4096;

/// The change in memory after which [`Limits::hold`] is told, so that
/// matching a short text costs nothing here.
const TELL_EVERY: usize = 64 * 1024;

/// What an evaluation has used.
pub struct Meter<'h> {
    limits: Option<&'h dyn Limits>,
    /// The work since the last check.
    work: Cell<usize>,
    /// The bytes of the text and its keys, held to the end.
    kept: Cell<usize>,
    /// The bytes of the matches held now.
    matches: Cell<usize>,
    /// The bytes the host was last told.
    told: Cell<usize>,
}

impl std::fmt::Debug for Meter<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Meter")
            .field("limited", &self.limits.is_some())
            .field("kept", &self.kept)
            .field("matches", &self.matches)
            .finish_non_exhaustive()
    }
}

impl<'h> Meter<'h> {
    /// A meter that reports to `limits`.
    #[must_use]
    pub fn new(limits: &'h dyn Limits) -> Self {
        Self::with(Some(limits))
    }

    /// A meter that stops nothing.
    #[must_use]
    pub fn unlimited() -> Self {
        Self::with(None)
    }

    fn with(limits: Option<&'h dyn Limits>) -> Self {
        Meter {
            limits,
            work: Cell::new(0),
            kept: Cell::new(0),
            matches: Cell::new(0),
            told: Cell::new(0),
        }
    }

    /// Counts `units` of work.
    ///
    /// # Errors
    /// [`XqftError::Stopped`] if the host stops the evaluation.
    #[inline]
    pub fn work(&self, units: usize) -> R<()> {
        let work = self.work.get().saturating_add(units);
        if work < CHECK_EVERY {
            self.work.set(work);
            return Ok(());
        }
        self.work.set(0);
        match self.limits {
            Some(l) => l.check().map_err(|Stopped| XqftError::Stopped),
            None => Ok(()),
        }
    }

    /// Counts `bytes` held until [`Self::clear`]: the text and its keys.
    pub(super) fn keep(&self, bytes: usize) -> R<()> {
        self.kept.set(self.kept.get().saturating_add(bytes));
        self.tell()
    }

    /// Counts `bytes` more held by matches.
    pub(super) fn grow(&self, bytes: usize) -> R<()> {
        self.matches.set(self.matches.get().saturating_add(bytes));
        self.tell()
    }

    /// The bytes held by matches, for [`Self::settle`].
    pub(super) fn held(&self) -> usize {
        self.matches.get()
    }

    /// The matches held are now those held at `base` and `m`: what led
    /// to `m` is gone.
    pub(super) fn settle(&self, base: usize, m: &[Match]) -> R<()> {
        self.work(m.len())?;
        let bytes = m.iter().map(|m| match_bytes(m.len())).sum();
        self.matches.set(base.saturating_add(bytes));
        self.tell()
    }

    /// The text and everything found in it is gone. The work counted
    /// stays, so many short texts are checked as one long one is.
    ///
    /// # Errors
    /// [`XqftError::Stopped`] if the host stops the evaluation.
    pub fn clear(&self) -> R<()> {
        self.kept.set(0);
        self.matches.set(0);
        self.tell()
    }

    fn tell(&self) -> R<()> {
        let now = self.kept.get().saturating_add(self.matches.get());
        if now.abs_diff(self.told.get()) < TELL_EVERY {
            return Ok(());
        }
        self.told.set(now);
        match self.limits {
            Some(l) => l.hold(now).map_err(|Stopped| XqftError::Stopped),
            None => Ok(()),
        }
    }
}

/// The bytes of a match of `n` string matches.
pub(super) fn match_bytes(n: usize) -> usize {
    size_of::<Match>().saturating_add(n.saturating_mul(size_of::<StringMatch>()))
}

/// The bytes of a word of `n` bytes kept as a `String`, with what the
/// allocator adds.
pub(super) fn word_bytes(n: usize) -> usize {
    size_of::<String>().saturating_add(n.max(16))
}

/// Settles `m` over `base` and gives it back.
pub(super) fn settled(meter: &Meter<'_>, base: usize, m: AllMatches) -> R<AllMatches> {
    meter.settle(base, &m.matches)?;
    Ok(m)
}
