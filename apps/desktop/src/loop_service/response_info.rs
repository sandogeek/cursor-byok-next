//! Accumulates one invocation's streamed output into the canonical message
//! Cursor reads back on the next turn.
//!
//! Cursor prefers `InferenceResponseInfo.messages` over its own stream-buffer
//! reconstruction, and the two differ in ways that decide replay: the buffer
//! path keeps a reasoning part only when its signature and model name survive,
//! and it loses the assistant message id. Emitting the canonical message keeps
//! the streamed parts verbatim, so a signed reasoning block is replayed as the
//! block the provider gave us instead of as raw chain of thought.
//!
//! This type is also the single owner of the per-block "summarized" flag and of
//! the tool calls still being streamed, because both the wire encoder and the
//! canonical message need them and two copies would drift.

use std::collections::HashMap;

use crate::{
    protocol::{json_struct, proto::inference::v1 as pb},
    provider::ModelEvent,
};

/// Assistant turn role, as `pb::InferenceResponseMessage` carries it. The
/// generated enum is `#[repr(i32)]`, and the field takes the wire integer.
const ROLE_ASSISTANT: i32 = 2;

/// One tool call being streamed: the id and name arrive with the start event and
/// the arguments accumulate across the following deltas until the end event.
struct PendingToolCall {
    call_id: String,
    name: String,
    arguments: String,
}

/// Builds the `response_info` frame for one invocation, in stream order.
pub(crate) struct ResponseInfo {
    message_id: String,
    model: String,
    text: String,
    reasoning: Vec<pb::InferenceReasoningPart>,
    tool_calls: Vec<pb::InferenceToolCall>,
    pending: HashMap<usize, PendingToolCall>,
    /// Whether the open thinking block's text is the provider's display summary.
    /// Cursor reads it per block, so it is recorded with the block instead of
    /// being a constant.
    reasoning_summarized: bool,
    /// The call reached its terminal event, so the message is a whole turn.
    finished: bool,
}

impl ResponseInfo {
    /// Starts the accumulator for one invocation of `model`.
    pub(crate) fn new(model: String, message_id: String) -> Self {
        Self {
            message_id,
            model,
            text: String::new(),
            reasoning: Vec::new(),
            tool_calls: Vec::new(),
            pending: HashMap::new(),
            reasoning_summarized: false,
            finished: false,
        }
    }

    /// Whether the last reasoning part is a text block still waiting for its
    /// signature. Only such a part may take more text or the signature; a
    /// redacted part is opaque and a signed part is closed.
    fn has_open_text_block(&self) -> bool {
        self.reasoning
            .last()
            .is_some_and(|part| !part.is_redacted && part.signature.is_none())
    }

    fn push_reasoning_part(&mut self, part: pb::InferenceReasoningPart) {
        self.reasoning.push(part);
    }

    /// Whether the current thinking block is a display summary.
    pub(crate) fn reasoning_summarized(&self) -> bool {
        self.reasoning_summarized
    }

    /// Whether the invocation reached its terminal event.
    pub(crate) fn is_finished(&self) -> bool {
        self.finished
    }

    /// Opens the tool call at `index`, returning the identity the encoder
    /// relays as the streaming start.
    pub(crate) fn begin_tool_call(
        &mut self,
        index: usize,
        call_id: String,
        name: String,
    ) -> (String, String) {
        self.pending.insert(
            index,
            PendingToolCall {
                call_id: call_id.clone(),
                name: name.clone(),
                arguments: String::new(),
            },
        );
        (call_id, name)
    }

    /// Appends one argument delta to the tool call at `index`, returning what
    /// the encoder relays. `None` when no call is open at that index.
    pub(crate) fn tool_arguments(&mut self, index: usize, delta: &str) -> Option<(String, String)> {
        let pending = self.pending.get_mut(&index)?;
        pending.arguments.push_str(delta);
        Some((pending.call_id.clone(), delta.to_owned()))
    }

    /// Closes the tool call at `index`, returning its full state for the
    /// encoder's completion frame. `None` when no call is open at that index.
    pub(crate) fn end_tool_call(&mut self, index: usize) -> Option<(String, String, String)> {
        let pending = self.pending.remove(&index)?;
        self.tool_calls.push(tool_call(
            pending.call_id.clone(),
            pending.name.clone(),
            &pending.arguments,
        ));
        Some((pending.call_id, pending.name, pending.arguments))
    }

    /// Folds one streamed event in, in stream order. Tool-call events go
    /// through the `*_tool_call` methods instead, because the encoder needs
    /// their return values.
    pub(crate) fn observe(&mut self, event: &ModelEvent) {
        match event {
            ModelEvent::TextDelta(text) => self.text.push_str(text),
            ModelEvent::ThinkingStart { summarized } => {
                self.reasoning_summarized = *summarized;
                self.reasoning.push(pb::InferenceReasoningPart::default());
            }
            ModelEvent::ThinkingDelta(text) => {
                if !self.has_open_text_block() {
                    self.push_reasoning_part(pb::InferenceReasoningPart::default());
                }
                if let Some(part) = self.reasoning.last_mut() {
                    part.text.push_str(text);
                }
            }
            ModelEvent::ThinkingSignature(signature) => {
                // The signature belongs to the open text block and closes it. A
                // redacted part, or a block that already has one, cannot take
                // it: the provider streamed the signature as its own block.
                if self.has_open_text_block() {
                    if let Some(part) = self.reasoning.last_mut() {
                        part.signature = Some(signature.clone());
                    }
                } else {
                    self.push_reasoning_part(pb::InferenceReasoningPart {
                        signature: Some(signature.clone()),
                        ..Default::default()
                    });
                }
            }
            ModelEvent::RedactedThinking(data) => {
                self.push_reasoning_part(pb::InferenceReasoningPart {
                    is_redacted: true,
                    redacted_data: Some(data.clone()),
                    ..Default::default()
                });
            }
            ModelEvent::Done(_) => self.finished = true,
            ModelEvent::Start { .. }
            | ModelEvent::TextStart
            | ModelEvent::TextEnd
            | ModelEvent::ThinkingEnd
            | ModelEvent::ToolCallStart { .. }
            | ModelEvent::ToolCallArgumentsDelta { .. }
            | ModelEvent::ToolCallEnd { .. }
            | ModelEvent::ProviderReplayState(_)
            | ModelEvent::Usage(_) => {}
        }
    }

    /// The frame to emit once the invocation is over, or `None` when the turn
    /// produced nothing to canonicalize.
    ///
    /// `None` on an empty turn is deliberate: an empty assistant message would
    /// replace the client's own error and cancellation handling.
    pub(crate) fn finish(self) -> Option<pb::InferenceResponseInfo> {
        if self.text.is_empty() && self.reasoning.is_empty() && self.tool_calls.is_empty() {
            return None;
        }
        let model = self.model;
        let reasoning = self
            .reasoning
            .into_iter()
            .map(|part| pb::InferenceReasoningPart {
                // Cursor keys replay on the part's model name: a summarized part
                // without one is dropped rather than replayed.
                model_name: part.model_name.or_else(|| Some(model.clone())),
                ..part
            })
            .collect();
        Some(pb::InferenceResponseInfo {
            id: self.message_id.clone(),
            model,
            created_at: crate::time::now_ms(),
            messages: vec![pb::InferenceResponseMessage {
                id: self.message_id,
                role: ROLE_ASSISTANT,
                content: (!self.text.is_empty()).then_some(self.text),
                tool_calls: self.tool_calls,
                tool_result: None,
                reasoning_parts: reasoning,
                // Left absent on purpose: this loop never receives the
                // provider's own message id, and a fabricated one would be
                // replayed as if it were the provider's.
                model_provider_message_id: None,
                openai_phase: None,
                openai_phase_null: None,
                assistant_part_order: Vec::new(),
                assistant_text_parts: Vec::new(),
                anthropic_native_content: None,
                lineage_tag: None,
            }],
            error_message: None,
            inference_extra_data: None,
            supports_self_summary: Some(true),
            early_compaction_context_token_threshold: None,
            self_summary_flavor: None,
        })
    }
}

/// A finished tool call in the canonical message's form. JSON object arguments
/// become a `Struct`; anything else is kept as raw text, which is what Cursor
/// writes for arguments that are not an object.
fn tool_call(call_id: String, name: String, arguments: &str) -> pb::InferenceToolCall {
    let (args, raw) = match serde_json::from_str::<serde_json::Value>(arguments) {
        Ok(object @ serde_json::Value::Object(_)) => (Some(json_struct(&object)), None),
        _ => (None, Some(arguments.to_owned())),
    };
    pb::InferenceToolCall {
        tool_call_id: call_id,
        tool_name: name,
        args,
        raw_tool_call_args: raw,
    }
}
