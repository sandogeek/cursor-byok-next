//! Adapts Cursor's client-owned Agent loop to configured plugin providers.

mod handshake;
mod inference;
mod knowledge;
mod model_vendor;
mod output;
mod overflow;
mod project;
mod response_info;
mod run_ready;
mod subagent_models;

pub use handshake::{AskQuestionGuidance, AskQuestionMode, AskQuestionSettings, SubagentMode};
pub(crate) use inference::{InferenceRoute, InferenceService, decode_append};
pub(crate) use knowledge::{JournalEntry, JournalOp, KnowledgeService, RuleRecord, RuleStore};
