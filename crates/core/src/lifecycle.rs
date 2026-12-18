//! Job lifecycle states and checked transitions.

use serde::{Deserialize, Serialize};

use crate::error::{AppError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Resolving,
    Planning,
    Downloading,
    Processing,
    Validating,
    Completed,
    Paused,
    NeedsInput,
    Failed,
    Cancelled,
}

impl JobState {
    pub fn as_str(&self) -> &'static str {
        match self {
            JobState::Queued => "queued",
            JobState::Resolving => "resolving",
            JobState::Planning => "planning",
            JobState::Downloading => "downloading",
            JobState::Processing => "processing",
            JobState::Validating => "validating",
            JobState::Completed => "completed",
            JobState::Paused => "paused",
            JobState::NeedsInput => "needs_input",
            JobState::Failed => "failed",
            JobState::Cancelled => "cancelled",
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            JobState::Completed | JobState::Failed | JobState::Cancelled
        )
    }

    pub fn can_transition_to(&self, next: JobState) -> bool {
        use JobState::*;
        match self {
            Queued => matches!(next, Resolving | Cancelled | Failed),
            Resolving => matches!(next, Planning | NeedsInput | Failed | Cancelled),
            Planning => matches!(
                next,
                Downloading | Completed | Failed | Cancelled | NeedsInput
            ),
            Downloading => matches!(next, Processing | Completed | Paused | Failed | Cancelled),
            Processing => matches!(next, Validating | Failed | Cancelled),
            Validating => matches!(next, Completed | Failed | Cancelled),
            Paused => matches!(next, Downloading | Cancelled | Failed),
            NeedsInput => matches!(next, Resolving | Cancelled | Failed),
            Completed | Failed | Cancelled => false,
        }
    }
}

pub struct StateMachine {
    state: JobState,
}

impl StateMachine {
    pub fn new() -> Self {
        Self {
            state: JobState::Queued,
        }
    }

    pub fn state(&self) -> JobState {
        self.state
    }

    pub fn transition(&mut self, next: JobState) -> Result<JobState> {
        if !self.state.can_transition_to(next) {
            return Err(AppError::internal(format!(
                "invalid job transition {} -> {}",
                self.state.as_str(),
                next.as_str()
            )));
        }
        self.state = next;
        Ok(next)
    }

    pub fn force(&mut self, next: JobState) {
        self.state = next;
    }
}

impl Default for StateMachine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn happy_path() {
        let mut sm = StateMachine::new();
        sm.transition(JobState::Resolving).unwrap();
        sm.transition(JobState::Planning).unwrap();
        sm.transition(JobState::Downloading).unwrap();
        sm.transition(JobState::Processing).unwrap();
        sm.transition(JobState::Validating).unwrap();
        sm.transition(JobState::Completed).unwrap();
        assert!(sm.transition(JobState::Downloading).is_err());
    }

    #[test]
    fn reject_skipped_stage() {
        let mut sm = StateMachine::new();
        assert!(sm.transition(JobState::Downloading).is_err());
    }
}
