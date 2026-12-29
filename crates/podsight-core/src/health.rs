use std::time::{Duration, SystemTime};

/// How long something may take to start, stop or recover before that is a
/// problem. Without it, every normal deploy would briefly show up as one.
const PATIENCE: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    /// It is failing, or takes too long to start or stop.
    NeedsAttention,
    /// Starting or stopping, and still within the normal time.
    Changing,
    /// As it should be. Also when it finished without an error.
    Healthy,
}

/// What the cluster says, from which time makes a [`Health`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    Fine,
    Failing,
    /// Starting or stopping, which is only a problem when it takes long.
    Changing {
        since: SystemTime,
    },
    /// Running again after a crash. Counts as a problem until it has kept
    /// running for a while, so a crashing pod doesn't jump between groups.
    Recovering {
        since: SystemTime,
    },
}

impl State {
    pub fn health(self, now: SystemTime) -> Health {
        let elapsed = |since| now.duration_since(since).unwrap_or_default();
        match self {
            Self::Changing { since } if elapsed(since) <= PATIENCE => Health::Changing,
            Self::Recovering { since } if elapsed(since) > PATIENCE => Health::Healthy,
            Self::Fine => Health::Healthy,
            Self::Failing | Self::Changing { .. } | Self::Recovering { .. } => {
                Health::NeedsAttention
            }
        }
    }
}
