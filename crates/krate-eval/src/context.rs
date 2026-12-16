//! Build-wide evaluation context, shared by every page and thread.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::regex::{CompiledRegex, RegexCache, RegexError};

/// Bounds that keep one evaluation from hanging or exhausting memory. Hitting
/// any of them makes the evaluation decline.
#[derive(Clone, Copy, Debug)]
pub struct EvalLimits {
    /// Interpreter steps (expressions, statements, loop iterations and
    /// builtin work) per top-level evaluation.
    pub max_steps: u64,
    /// Nesting depth of evaluation (expressions, statements and calls).
    pub max_depth: u32,
    /// Array elements, map entries and string code units allocated per
    /// top-level evaluation.
    pub max_alloc: u64,
    /// Longest string, in UTF-16 code units.
    pub max_string_len: usize,
    /// Longest array.
    pub max_array_len: usize,
    /// Upper bound on regex backtracking work, n^(k+1) for an input of n
    /// code units and k variable quantifiers.
    pub regex_budget: f64,
}

impl Default for EvalLimits {
    fn default() -> Self {
        Self {
            max_steps: 2_000_000,
            max_depth: 200,
            max_alloc: 8_000_000,
            max_string_len: 1 << 22,
            max_array_len: 1 << 20,
            regex_budget: 5e7,
        }
    }
}

/// The instant `Date.now()` and `new Date()` evaluate to during a build.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BuildClock {
    now_ms: f64,
}

impl BuildClock {
    /// A clock fixed at `ms` milliseconds since the epoch (truncated to an
    /// integral time value).
    pub fn fixed(ms: f64) -> Self {
        Self { now_ms: ms.trunc() }
    }

    /// SOURCE_DATE_EPOCH (integer seconds) when it is set and valid,
    /// otherwise the current time.
    pub fn from_env() -> Self {
        Self::from_source_date_epoch(std::env::var("SOURCE_DATE_EPOCH").ok().as_deref())
    }

    /// The clock for a given SOURCE_DATE_EPOCH value (None when unset).
    pub fn from_source_date_epoch(value: Option<&str>) -> Self {
        if let Some(secs) = value.and_then(|v| v.trim().parse::<i64>().ok())
            && (-8_640_000_000_000..=8_640_000_000_000).contains(&secs)
        {
            return Self::fixed(secs as f64 * 1000.0);
        }
        let ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        Self::fixed(ms as f64)
    }

    /// Milliseconds since the epoch.
    pub fn now_ms(self) -> f64 {
        self.now_ms
    }
}

/// Immutable build configuration plus a synchronized regex cache. One
/// context is created per build and shared (by reference or `Arc`) by the
/// evaluators of every page, on any thread.
#[derive(Debug)]
pub struct EvalContext {
    clock: BuildClock,
    limits: EvalLimits,
    regexes: RegexCache,
}

impl EvalContext {
    pub fn new(clock: BuildClock, limits: EvalLimits) -> Self {
        Self {
            clock,
            limits,
            regexes: RegexCache::default(),
        }
    }

    /// A context using SOURCE_DATE_EPOCH (or now) and default limits.
    pub fn from_env() -> Self {
        Self::new(BuildClock::from_env(), EvalLimits::default())
    }

    pub fn clock(&self) -> BuildClock {
        self.clock
    }

    pub fn limits(&self) -> &EvalLimits {
        &self.limits
    }

    pub(crate) fn regex(
        &self,
        pattern: &str,
        flags: &str,
    ) -> Result<Arc<CompiledRegex>, RegexError> {
        self.regexes.get(pattern, flags)
    }
}

impl Default for EvalContext {
    fn default() -> Self {
        Self::from_env()
    }
}
