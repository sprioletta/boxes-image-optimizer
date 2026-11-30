//! Persistent-job domain primitives and transition policy.
//!
//! This module intentionally contains no filesystem mutation, libvirt, QEMU,
//! SQLite or GTK code. It defines the state vocabulary and validates transitions
//! before the worker persistence layer is implemented.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Validating,
    Preparing,
    BackingUp,
    Compressing,
    Verifying,
    Installing,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
    RecoveryRequired,
    Recovered,
    RolledBack,
    ManualInterventionRequired,
}

impl JobState {
    /// States whose work may have produced side effects when a worker stops.
    pub fn is_active(self) -> bool {
        matches!(
            self,
            Self::Validating
                | Self::Preparing
                | Self::BackingUp
                | Self::Compressing
                | Self::Verifying
                | Self::Installing
        )
    }

    /// States that must be reconciled before any further job action.
    pub fn requires_reconciliation(self) -> bool {
        matches!(self, Self::Interrupted | Self::RecoveryRequired)
    }

    /// Canonical persisted representation shared by SQLite and audit history.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Validating => "validating",
            Self::Preparing => "preparing",
            Self::BackingUp => "backing_up",
            Self::Compressing => "compressing",
            Self::Verifying => "verifying",
            Self::Installing => "installing",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
            Self::RecoveryRequired => "recovery_required",
            Self::Recovered => "recovered",
            Self::RolledBack => "rolled_back",
            Self::ManualInterventionRequired => "manual_intervention_required",
        }
    }

    /// Parse the canonical persisted representation of a job state.
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "queued" => Ok(Self::Queued),
            "validating" => Ok(Self::Validating),
            "preparing" => Ok(Self::Preparing),
            "backing_up" => Ok(Self::BackingUp),
            "compressing" => Ok(Self::Compressing),
            "verifying" => Ok(Self::Verifying),
            "installing" => Ok(Self::Installing),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            "interrupted" => Ok(Self::Interrupted),
            "recovery_required" => Ok(Self::RecoveryRequired),
            "recovered" => Ok(Self::Recovered),
            "rolled_back" => Ok(Self::RolledBack),
            "manual_intervention_required" => Ok(Self::ManualInterventionRequired),
            _ => Err(format!("unknown job state: {value}")),
        }
    }

    /// Stable SQLite values for states considered active across worker restarts.
    pub fn active_state_names() -> [&'static str; 6] {
        [
            Self::Validating.as_str(),
            Self::Preparing.as_str(),
            Self::BackingUp.as_str(),
            Self::Compressing.as_str(),
            Self::Verifying.as_str(),
            Self::Installing.as_str(),
        ]
    }

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed
                | Self::Failed
                | Self::Cancelled
                | Self::Recovered
                | Self::RolledBack
                | Self::ManualInterventionRequired
        )
    }

    /// Whether cancellation can be accepted without crossing the installation
    /// boundary. Installation and recovery states cannot be cancelled.
    pub fn cancellation_allowed(self) -> bool {
        matches!(
            self,
            Self::Queued | Self::Validating | Self::Preparing | Self::BackingUp | Self::Compressing
        )
    }

    /// Validate one state transition. Recovery transitions are intentionally
    /// explicit; an interrupted job must not be resumed by guessing.
    pub fn allows(self, next: Self) -> bool {
        use JobState::*;
        match self {
            Queued => matches!(next, Validating | Cancelled | Failed),
            Validating => matches!(
                next,
                Preparing | Failed | Cancelled | Interrupted | RecoveryRequired
            ),
            Preparing => matches!(
                next,
                BackingUp | Failed | Cancelled | Interrupted | RecoveryRequired
            ),
            BackingUp => matches!(
                next,
                Compressing | Failed | Cancelled | Interrupted | RecoveryRequired
            ),
            Compressing => matches!(
                next,
                Verifying | Failed | Cancelled | Interrupted | RecoveryRequired
            ),
            Verifying => matches!(next, Installing | Failed | Interrupted | RecoveryRequired),
            Installing => matches!(next, Completed | Failed | Interrupted | RecoveryRequired),
            // An interrupted operation has unknown on-disk side effects.
            // It may only enter the reconciliation gate (or be quarantined
            // for manual intervention); it must never be declared recovered
            // or rolled back directly from the interrupted state.
            Interrupted => matches!(next, RecoveryRequired | ManualInterventionRequired),
            // Recovery outcomes stay disabled until a dedicated coordinator can
            // prove the source, backup and staging-file identities. Generic
            // state transitions must never assert that recovery succeeded.
            RecoveryRequired => matches!(next, ManualInterventionRequired),
            Failed
            | Cancelled
            | Completed
            | Recovered
            | RolledBack
            | ManualInterventionRequired => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::JobState;
    use super::JobState::*;

    #[test]
    fn lifecycle_classification_covers_every_state() {
        let active = [
            Validating,
            Preparing,
            BackingUp,
            Compressing,
            Verifying,
            Installing,
        ];
        let reconciliation = [Interrupted, RecoveryRequired];
        let terminal = [
            Completed,
            Failed,
            Cancelled,
            Recovered,
            RolledBack,
            ManualInterventionRequired,
        ];

        for state in [
            Queued,
            Validating,
            Preparing,
            BackingUp,
            Compressing,
            Verifying,
            Installing,
            Completed,
            Failed,
            Cancelled,
            Interrupted,
            RecoveryRequired,
            Recovered,
            RolledBack,
            ManualInterventionRequired,
        ] {
            assert_eq!(state.is_active(), active.contains(&state));
            assert_eq!(
                state.requires_reconciliation(),
                reconciliation.contains(&state)
            );
            assert_eq!(state.is_terminal(), terminal.contains(&state));
        }
        assert_eq!(super::JobState::active_state_names().len(), active.len());
    }

    #[test]
    fn persisted_state_names_round_trip_for_every_state() {
        let states = [
            Queued,
            Validating,
            Preparing,
            BackingUp,
            Compressing,
            Verifying,
            Installing,
            Completed,
            Failed,
            Cancelled,
            Interrupted,
            RecoveryRequired,
            Recovered,
            RolledBack,
            ManualInterventionRequired,
        ];

        for state in states {
            assert_eq!(JobState::parse(state.as_str()), Ok(state));
            assert_eq!(
                serde_json::to_value(state).unwrap().as_str(),
                Some(state.as_str())
            );
        }
        assert!(JobState::parse("unknown").is_err());
    }

    #[test]
    fn accepts_only_forward_workflow_transitions() {
        assert!(Queued.allows(Validating));
        assert!(Validating.allows(Preparing));
        assert!(Preparing.allows(BackingUp));
        assert!(BackingUp.allows(Compressing));
        assert!(Compressing.allows(Verifying));
        assert!(Verifying.allows(Installing));
        assert!(Installing.allows(Completed));
        assert!(!Completed.allows(Validating));
        assert!(!Compressing.allows(Preparing));
        assert!(!Queued.allows(Completed));
    }

    #[test]
    fn exhaustive_transition_matrix_rejects_every_unlisted_transition() {
        let states = [
            Queued,
            Validating,
            Preparing,
            BackingUp,
            Compressing,
            Verifying,
            Installing,
            Completed,
            Failed,
            Cancelled,
            Interrupted,
            RecoveryRequired,
            Recovered,
            RolledBack,
            ManualInterventionRequired,
        ];
        let allowed = [
            (Queued, Validating),
            (Queued, Cancelled),
            (Queued, Failed),
            (Validating, Preparing),
            (Validating, Failed),
            (Validating, Cancelled),
            (Validating, Interrupted),
            (Validating, RecoveryRequired),
            (Preparing, BackingUp),
            (Preparing, Failed),
            (Preparing, Cancelled),
            (Preparing, Interrupted),
            (Preparing, RecoveryRequired),
            (BackingUp, Compressing),
            (BackingUp, Failed),
            (BackingUp, Cancelled),
            (BackingUp, Interrupted),
            (BackingUp, RecoveryRequired),
            (Compressing, Verifying),
            (Compressing, Failed),
            (Compressing, Cancelled),
            (Compressing, Interrupted),
            (Compressing, RecoveryRequired),
            (Verifying, Installing),
            (Verifying, Failed),
            (Verifying, Interrupted),
            (Verifying, RecoveryRequired),
            (Installing, Completed),
            (Installing, Failed),
            (Installing, Interrupted),
            (Installing, RecoveryRequired),
            (Interrupted, RecoveryRequired),
            (Interrupted, ManualInterventionRequired),
            (RecoveryRequired, ManualInterventionRequired),
        ];

        for from in states {
            for to in states {
                assert_eq!(
                    from.allows(to),
                    allowed.contains(&(from, to)),
                    "unexpected transition policy for {from:?} -> {to:?}"
                );
            }
        }
    }

    #[test]
    fn cancellation_is_restricted_to_pre_install_states() {
        assert!(Queued.cancellation_allowed());
        assert!(Validating.cancellation_allowed());
        assert!(Preparing.cancellation_allowed());
        assert!(BackingUp.cancellation_allowed());
        assert!(Compressing.cancellation_allowed());
        assert!(!Verifying.cancellation_allowed());
        assert!(!Installing.cancellation_allowed());
        assert!(!RecoveryRequired.cancellation_allowed());
    }

    #[test]
    fn interruption_requires_explicit_recovery_or_safe_terminal_resolution() {
        // Queued work has not started; worker restart must leave it queued.
        assert!(!Queued.allows(Interrupted));
        assert!(Interrupted.allows(RecoveryRequired));
        assert!(!Interrupted.allows(Recovered));
        assert!(!Interrupted.allows(RolledBack));
        assert!(Interrupted.allows(ManualInterventionRequired));
        assert!(!Interrupted.allows(Completed));
        assert!(!Interrupted.allows(Validating));
        assert!(!RecoveryRequired.allows(Recovered));
        assert!(!RecoveryRequired.allows(RolledBack));
        assert!(RecoveryRequired.allows(ManualInterventionRequired));
        assert!(!RecoveryRequired.allows(Compressing));
    }

    #[test]
    fn terminal_states_are_immutable() {
        for state in [
            Completed,
            Failed,
            Cancelled,
            Recovered,
            RolledBack,
            ManualInterventionRequired,
        ] {
            assert!(state.is_terminal());
            assert!(!state.allows(Validating));
        }
        assert!(!Queued.is_terminal());
        assert!(!Interrupted.is_terminal());
        assert!(!RecoveryRequired.is_terminal());
    }
}
