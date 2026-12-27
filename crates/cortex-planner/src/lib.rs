//! Planning, execution and verification.
//!
//! The loop is: decompose a goal into steps with explicit acceptance criteria,
//! propose a concrete change for each step, then **run a command that decides
//! whether the step is actually done**. A step that no command has checked stays
//! `Proposed`, and the system will not call it finished.
//!
//! Self-modification lives here too: a proposal that changes cortex itself is
//! applied to a git worktree, verified, and rolled back automatically if the
//! verification fails.

pub mod exec;
pub mod planner;
pub mod selfmod;
pub mod validation;
pub mod verify;

pub use exec::{StepExecutor, StepOutcome};
pub use planner::Planner;
pub use selfmod::{ApplyOutcome, Proposal, ProposedFile, SelfModifier};
pub use verify::{run_command, CommandResult};
