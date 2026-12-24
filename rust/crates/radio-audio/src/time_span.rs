use std::iter::Sum;
use std::ops::{Add, AddAssign, Mul, Neg, Sub, SubAssign};
use std::time::Duration;

/// Duree signee en ticks de 100 ns, comme le `TimeSpan` de .NET.
///
/// Le moteur convertit sans cesse des durees en frames et inversement ; garder la meme resolution, la meme troncature et le meme signe
/// (`std::time::Duration` n'en a pas) garantit que chaque point de montage tombe sur la meme frame que dans la version C#.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimeSpan(i64);

impl TimeSpan {
    pub const TICKS_PER_MILLISECOND: i64 = 10_000;
    pub const TICKS_PER_SECOND: i64 = 10_000_000;
    pub const ZERO: TimeSpan = TimeSpan(0);
    pub const MAX: TimeSpan = TimeSpan(i64::MAX);

    pub const fn from_ticks(ticks: i64) -> Self {
        TimeSpan(ticks)
    }

    pub const fn from_millis(ms: i64) -> Self {
        TimeSpan(ms.saturating_mul(Self::TICKS_PER_MILLISECOND))
    }

    pub const fn from_secs(seconds: i64) -> Self {
        TimeSpan(seconds.saturating_mul(Self::TICKS_PER_SECOND))
    }

    /// `TimeSpan.FromSeconds(double)` : troncature au tick. Hors bornes : borne la plus proche ; NaN : zero.
    pub fn from_secs_f64(seconds: f64) -> Self {
        TimeSpan((seconds * Self::TICKS_PER_SECOND as f64) as i64)
    }

    /// `TimeSpan.FromMilliseconds(double)` : troncature au tick.
    pub fn from_millis_f64(ms: f64) -> Self {
        TimeSpan((ms * Self::TICKS_PER_MILLISECOND as f64) as i64)
    }

    pub const fn ticks(self) -> i64 {
        self.0
    }

    pub fn total_seconds(self) -> f64 {
        self.0 as f64 / Self::TICKS_PER_SECOND as f64
    }

    pub fn total_milliseconds(self) -> f64 {
        self.0 as f64 / Self::TICKS_PER_MILLISECOND as f64
    }

    pub const fn is_negative(self) -> bool {
        self.0 < 0
    }

    /// Duree standard ; une duree negative donne zero.
    pub fn to_duration(self) -> Duration {
        let ticks = self.0.max(0) as u64;
        Duration::new(
            ticks / Self::TICKS_PER_SECOND as u64,
            (ticks % Self::TICKS_PER_SECOND as u64) as u32 * 100,
        )
    }
}

impl From<Duration> for TimeSpan {
    fn from(d: Duration) -> Self {
        TimeSpan(i64::try_from(d.as_nanos() / 100).unwrap_or(i64::MAX))
    }
}

impl Add for TimeSpan {
    type Output = TimeSpan;
    fn add(self, rhs: TimeSpan) -> TimeSpan {
        TimeSpan(self.0.saturating_add(rhs.0))
    }
}

impl AddAssign for TimeSpan {
    fn add_assign(&mut self, rhs: TimeSpan) {
        *self = *self + rhs;
    }
}

impl Sub for TimeSpan {
    type Output = TimeSpan;
    fn sub(self, rhs: TimeSpan) -> TimeSpan {
        TimeSpan(self.0.saturating_sub(rhs.0))
    }
}

impl SubAssign for TimeSpan {
    fn sub_assign(&mut self, rhs: TimeSpan) {
        *self = *self - rhs;
    }
}

impl Neg for TimeSpan {
    type Output = TimeSpan;
    fn neg(self) -> TimeSpan {
        TimeSpan(self.0.saturating_neg())
    }
}

impl Mul<i64> for TimeSpan {
    type Output = TimeSpan;
    fn mul(self, rhs: i64) -> TimeSpan {
        TimeSpan(self.0.saturating_mul(rhs))
    }
}

impl Sum for TimeSpan {
    fn sum<I: Iterator<Item = TimeSpan>>(iter: I) -> TimeSpan {
        iter.fold(TimeSpan::ZERO, Add::add)
    }
}
