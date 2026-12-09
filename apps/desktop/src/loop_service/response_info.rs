//! Encodes one invocation's streamed `ModelEvent`s onto Cursor's wire stream
//! and accumulates them into the canonical `InferenceResponseInfo` frame.
//!
//! Keeping wire framing and canonical accumulation inside one state machine
//! ensures both views agree on per-block `is_already_summarized` flags,
//! interleaved part order, and in-flight tool calls without a split call order
//! between two modules.
//!
//! Cursor prefers `InferenceResponseInfo.messages` over its own stream-buffer
//! reconstruction, and the two differ in ways that decide replay: the buffer
//! path keeps a reasoning part only when its signature and model name survive,
//! and it loses the assistant message id. Emitting the canonical message keeps
//! the streamed parts verbatim, so a signed reasoning block is replayed as the
//! block the provider gave us instead of as raw chain of thought.

use std::collections::BTreeMap;

use crate::{
    model::{ProviderReplayState, Usage},
    protocol::{proto::inference::v1 as pb, try_json_struct_from_str},
    provider::ModelEvent,
    saturating,
};

use super::run_ready::SUPPORTS_SELF_SUMMARY;

/// Assistant turn role, as `pb::InferenceResponseMessage` carries it. The
/// generated enum is `#[repr(i32)]`, and the field takes the wire integer.
const ROLE_ASSISTANT: i32 = 2;

/// One tool call being streamed: `slot` reserves its position in `tool_slots`
/// and `part_order` when `ToolCallStart` arrives, while `arguments`
/// accumulates until `ToolCallEnd`.
struct PendingToolCall {
    slot: usize,
    call_id: String,
    name: String,
    arguments: String,
}

/// Lifecycle of the current reasoning block across streamed events.
///
/// Anthropic emits `ThinkingEnd` *before* `ThinkingSignature` for the same
/// block, so `Closed` keeps both the block's `summarized` flag and the index
/// of its materialized part (if non-empty) until either a trailing signature
/// arrives or another content event closes the window.
enum ThinkingState {
    Idle,
    Open {
        summarized: bool,
        text: String,
    },
    Closed {
        summarized: bool,
        part_index: Option<usize>,
    },
}

/// Encodes one invocation's `ModelEvent` stream onto wire frames and collects
/// the canonical `InferenceResponseInfo` emitted before `invocation_end`.
pub(crate) struct ResponseEncoder {
    message_id: String,
    model: String,
    open_text: String,
    text_parts: Vec<String>,
    reasoning: Vec<pb::InferenceReasoningPart>,
    thinking: ThinkingState,
    pending_tools: BTreeMap<usize, PendingToolCall>,
    /// The tool call currently streaming on the wire. Cursor's `daemon.cjs`
    /// keeps a single active `currentStream` and closes it (recording its
    /// `toolCallId` in `handledToolCalls`) as soon as a different `tool_call_id`
    /// arrives; buffering concurrent tool calls until the active one ends keeps
    /// every call's start/delta/end contiguous and avoids
    /// `nal.tool_call.duplicate_inbound_id` warnings.
    active_tool: Option<usize>,
    /// Completed tool calls that ended while another tool call was still active
    /// on the wire, waiting to be emitted once the active call finishes.
    queued_completed_tools: Vec<pb::InferenceToolCallStreamPart>,
    tool_slots: Vec<(usize, Option<pb::InferenceToolCall>)>,
    part_order: Vec<i32>,
    replay_state: Option<ProviderReplayState>,
    /// The invocation reached `ModelEvent::Done`, so the turn is complete.
    finished: bool,
}

impl ResponseEncoder {
    /// Starts the encoder for one invocation of `model`.
    pub(crate) fn new(model: String, message_id: String) -> Self {
        Self {
            message_id,
            model,
            open_text: String::new(),
            text_parts: Vec::new(),
            reasoning: Vec::new(),
            thinking: ThinkingState::Idle,
            pending_tools: BTreeMap::new(),
            active_tool: None,
            queued_completed_tools: Vec::new(),
            tool_slots: Vec::new(),
            part_order: Vec::new(),
            replay_state: None,
            finished: false,
        }
    }

    /// Processes one normalized provider event, emitting any wire frames to
    /// `send` and folding the same event into the canonical message.
    pub(crate) fn push(
        &mut self,
        event: &ModelEvent,
        context_window_tokens: Option<u64>,
        send: &mut impl FnMut(pb::InferenceStreamResponse),
    ) {
        use pb::inference_stream_response::Response;

        match event {
            ModelEvent::Start { model_call_id } => {
                send(stream_response(Response::InvocationId(
                    pb::InferenceInvocationIdInfo {
                        invocation_id: model_call_id.clone(),
                    },
                )));
            }
            ModelEvent::TextStart | ModelEvent::TextDelta(_) | ModelEvent::TextEnd => {
                self.push_text(event, send);
            }
            ModelEvent::ThinkingStart { .. }
            | ModelEvent::ThinkingDelta(_)
            | ModelEvent::ThinkingEnd
            | ModelEvent::ThinkingSignature(_)
            | ModelEvent::RedactedThinking(_) => self.push_thinking(event, send),
            ModelEvent::ToolCallStart { .. }
            | ModelEvent::ToolCallArgumentsDelta { .. }
            | ModelEvent::ToolCallEnd { .. } => self.push_tool_call(event, send),
            ModelEvent::Usage(usage) => {
                for response in usage_responses(*usage, context_window_tokens) {
                    send(response);
                }
            }
            ModelEvent::ProviderReplayState(state) => {
                // Anthropic replay state is already reconstructed from
                // `reasoning_parts` (`signature` / `redacted_data`). Other
                // protocols (such as OpenAI Responses `encrypted_content` items
                // and Chat `reasoning_content`) have no `InferenceReasoningPart`
                // fields, so we preserve them via `anthropic_native_content`,
                // which Cursor's client passes back verbatim across turns.
                if state.provider_kind != "anthropic" {
                    self.replay_state = Some(state.clone());
                }
            }
            ModelEvent::Done(_) => {
                self.flush_open_text();
                self.close_thinking();
                self.flush_pending_tools_to_wire(send);
                self.finished = true;
            }
            ModelEvent::Citation { .. } => {}
        }
    }

    /// The canonical `response_info` frame once the invocation reached `Done`,
    /// or `None` when the turn is incomplete or produced nothing to
    /// canonicalize.
    ///
    /// `None` on an incomplete or empty turn is deliberate: an empty or partial
    /// assistant message would replace the client's own error and cancellation
    /// handling.
    pub(crate) fn finish(mut self) -> Option<pb::InferenceResponseInfo> {
        if !self.finished {
            return None;
        }
        self.flush_open_text();
        self.close_thinking();
        self.flush_pending_tools();
        if self.text_parts.is_empty()
            && self.reasoning.is_empty()
            && self.tool_slots.is_empty()
            && self.replay_state.is_none()
        {
            return None;
        }
        let model = self.model;
        let content = (!self.text_parts.is_empty()).then(|| self.text_parts.concat());
        let bucketed = is_bucketed_part_order(&self.part_order);
        let (assistant_part_order, assistant_text_parts) = if bucketed {
            (Vec::new(), Vec::new())
        } else {
            let text_parts = if self.text_parts.len() > 1 {
                self.text_parts
            } else {
                Vec::new()
            };
            (self.part_order, text_parts)
        };
        let reasoning = self
            .reasoning
            .into_iter()
            .map(|part| pb::InferenceReasoningPart {
                // Cursor keys replay on the part's model name: a summarized part
                // without one is dropped rather than replayed.
                model_name: Some(model.clone()),
                ..part
            })
            .collect();
        let mut completed: Vec<(usize, pb::InferenceToolCall)> = self
            .tool_slots
            .into_iter()
            .filter_map(|(index, call)| call.map(|call| (index, call)))
            .collect();
        // When an explicit `assistant_part_order` is emitted, `tool_calls` must
        // stay in the exact slot order reserved into `part_order`; sorting by
        // `index` here would swap interleaved tool calls relative to text.
        if bucketed {
            completed.sort_by_key(|(index, _)| *index);
        }
        let tool_calls = completed.into_iter().map(|(_, call)| call).collect();
        let anthropic_native_content = self
            .replay_state
            .as_ref()
            .and_then(|state| serde_json::to_string(state).ok());
        Some(pb::InferenceResponseInfo {
            id: self.message_id.clone(),
            model,
            created_at: crate::time::now_ms(),
            messages: vec![pb::InferenceResponseMessage {
                id: self.message_id,
                role: ROLE_ASSISTANT,
                content,
                tool_calls,
                tool_result: None,
                reasoning_parts: reasoning,
                // Left absent on purpose: this loop never receives the
                // provider's own message id, and a fabricated one would be
                // replayed as if it were the provider's.
                model_provider_message_id: None,
                openai_phase: None,
                openai_phase_null: None,
                assistant_part_order,
                assistant_text_parts,
                anthropic_native_content,
                lineage_tag: None,
            }],
            error_message: None,
            inference_extra_data: None,
            supports_self_summary: Some(SUPPORTS_SELF_SUMMARY),
            early_compaction_context_token_threshold: None,
            self_summary_flavor: None,
        })
    }

    fn push_text(
        &mut self,
        event: &ModelEvent,
        send: &mut impl FnMut(pb::InferenceStreamResponse),
    ) {
        use pb::inference_stream_response::Response;

        match event {
            ModelEvent::TextStart => {
                self.close_thinking();
                self.flush_open_text();
            }
            ModelEvent::TextDelta(text) => {
                if text.is_empty() {
                    return;
                }
                self.close_thinking();
                self.open_text.push_str(text);
                send(stream_response(Response::TextPart(
                    pb::InferenceTextStreamPart {
                        text: text.clone(),
                        is_final: false,
                    },
                )));
            }
            ModelEvent::TextEnd => {
                self.close_thinking();
                self.flush_open_text();
                send(stream_response(Response::TextPart(
                    pb::InferenceTextStreamPart {
                        text: String::new(),
                        is_final: true,
                    },
                )));
            }
            _ => unreachable!("push_text only receives text events"),
        }
    }

    fn push_thinking(
        &mut self,
        event: &ModelEvent,
        send: &mut impl FnMut(pb::InferenceStreamResponse),
    ) {
        use pb::inference_stream_response::Response;

        match event {
            // `ThinkingStart` is a boundary marker, not output: upstream sends
            // no frame for it, and an empty thinking frame would become an
            // empty reasoning part on the client. Nothing is pushed into
            // `reasoning` until non-empty text or a signature arrives.
            ModelEvent::ThinkingStart { summarized } => {
                self.flush_open_text();
                self.close_thinking();
                self.thinking = ThinkingState::Open {
                    summarized: *summarized,
                    text: String::new(),
                };
            }
            ModelEvent::ThinkingDelta(delta) => {
                if delta.is_empty() {
                    return;
                }
                self.flush_open_text();
                let summarized = self.push_thinking_delta(delta);
                send(stream_response(Response::ThinkingPart(
                    pb::InferenceThinkingStreamPart {
                        text: delta.clone(),
                        is_already_summarized: Some(summarized),
                        ..Default::default()
                    },
                )));
            }
            ModelEvent::ThinkingEnd => {
                let summarized = self.end_thinking();
                send(stream_response(Response::ThinkingPart(
                    pb::InferenceThinkingStreamPart {
                        text: String::new(),
                        is_final: true,
                        is_already_summarized: Some(summarized),
                        ..Default::default()
                    },
                )));
            }
            ModelEvent::ThinkingSignature(signature) => {
                let summarized = self.push_thinking_signature(signature);
                send(stream_response(Response::ThinkingPart(
                    pb::InferenceThinkingStreamPart {
                        text: String::new(),
                        signature: Some(signature.clone()),
                        is_final: true,
                        is_already_summarized: Some(summarized),
                        ..Default::default()
                    },
                )));
            }
            ModelEvent::RedactedThinking(data) => {
                self.flush_open_text();
                self.close_thinking();
                self.push_reasoning_part(pb::InferenceReasoningPart {
                    is_redacted: true,
                    redacted_data: Some(data.clone()),
                    ..Default::default()
                });
                send(stream_response(Response::ThinkingPart(
                    pb::InferenceThinkingStreamPart {
                        text: String::new(),
                        redacted_data: Some(data.clone()),
                        is_final: true,
                        ..Default::default()
                    },
                )));
            }
            _ => unreachable!("push_thinking only receives thinking events"),
        }
    }

    fn push_tool_call(
        &mut self,
        event: &ModelEvent,
        send: &mut impl FnMut(pb::InferenceStreamResponse),
    ) {
        use pb::inference_stream_response::Response;

        self.flush_open_text();
        self.close_thinking();
        match event {
            ModelEvent::ToolCallStart {
                index,
                call_id,
                name,
            } => {
                if let Some(previous) = self.pending_tools.remove(index) {
                    let end_part = tool_call_end(
                        *index,
                        previous.call_id.clone(),
                        previous.name.clone(),
                        previous.arguments.clone(),
                    );
                    self.complete_tool_slot(previous);
                    if self.active_tool == Some(*index) {
                        send(stream_response(Response::ToolCallPart(end_part)));
                        self.active_tool = None;
                        self.drain_buffered_tools(send);
                    } else {
                        self.queued_completed_tools.push(end_part);
                    }
                }
                let slot = self.reserve_tool_slot(*index);
                self.pending_tools.insert(
                    *index,
                    PendingToolCall {
                        slot,
                        call_id: call_id.clone(),
                        name: name.clone(),
                        arguments: String::new(),
                    },
                );
                if self.active_tool.is_none() {
                    self.active_tool = Some(*index);
                    send(stream_response(Response::ToolCallPart(tool_call_start(
                        *index,
                        call_id.clone(),
                        name.clone(),
                    ))));
                }
            }
            ModelEvent::ToolCallArgumentsDelta { index, delta } => {
                let Some(pending) = self.pending_tools.get_mut(index) else {
                    return;
                };
                pending.arguments.push_str(delta);
                if self.active_tool == Some(*index) {
                    send(stream_response(Response::ToolCallPart(
                        tool_call_arguments(*index, pending.call_id.clone(), delta.clone()),
                    )));
                }
            }
            ModelEvent::ToolCallEnd { index } => {
                let Some(pending) = self.pending_tools.remove(index) else {
                    return;
                };
                let end_part = tool_call_end(
                    *index,
                    pending.call_id.clone(),
                    pending.name.clone(),
                    pending.arguments.clone(),
                );
                self.complete_tool_slot(pending);
                if self.active_tool == Some(*index) {
                    send(stream_response(Response::ToolCallPart(end_part)));
                    self.active_tool = None;
                    self.drain_buffered_tools(send);
                } else {
                    self.queued_completed_tools.push(end_part);
                }
            }
            _ => unreachable!("push_tool_call only receives tool-call events"),
        }
    }

    fn push_thinking_delta(&mut self, delta: &str) -> bool {
        match &mut self.thinking {
            ThinkingState::Open { summarized, text } => {
                text.push_str(delta);
                *summarized
            }
            ThinkingState::Idle | ThinkingState::Closed { .. } => {
                // An implicit block without `ThinkingStart` must never inherit
                // `summarized = true` from an earlier block.
                self.thinking = ThinkingState::Open {
                    summarized: false,
                    text: delta.to_owned(),
                };
                false
            }
        }
    }

    fn end_thinking(&mut self) -> bool {
        match std::mem::replace(&mut self.thinking, ThinkingState::Idle) {
            ThinkingState::Open { summarized, text } => {
                let part_index = if text.is_empty() {
                    None
                } else {
                    Some(self.push_reasoning_part(pb::InferenceReasoningPart {
                        text,
                        ..Default::default()
                    }))
                };
                self.thinking = ThinkingState::Closed {
                    summarized,
                    part_index,
                };
                summarized
            }
            ThinkingState::Idle | ThinkingState::Closed { .. } => false,
        }
    }

    fn push_thinking_signature(&mut self, signature: &str) -> bool {
        match std::mem::replace(&mut self.thinking, ThinkingState::Idle) {
            ThinkingState::Closed {
                summarized,
                part_index,
            } => {
                if let Some(index) = part_index {
                    self.reasoning[index].signature = Some(signature.to_owned());
                } else {
                    self.flush_open_text();
                    self.push_reasoning_part(pb::InferenceReasoningPart {
                        signature: Some(signature.to_owned()),
                        ..Default::default()
                    });
                }
                summarized
            }
            ThinkingState::Open { summarized, text } => {
                self.flush_open_text();
                self.push_reasoning_part(pb::InferenceReasoningPart {
                    text,
                    signature: Some(signature.to_owned()),
                    ..Default::default()
                });
                summarized
            }
            ThinkingState::Idle => {
                self.flush_open_text();
                self.push_reasoning_part(pb::InferenceReasoningPart {
                    signature: Some(signature.to_owned()),
                    ..Default::default()
                });
                false
            }
        }
    }

    fn close_thinking(&mut self) {
        if let ThinkingState::Open { text, .. } =
            std::mem::replace(&mut self.thinking, ThinkingState::Idle)
            && !text.is_empty()
        {
            self.push_reasoning_part(pb::InferenceReasoningPart {
                text,
                ..Default::default()
            });
        }
    }

    fn flush_open_text(&mut self) {
        if !self.open_text.is_empty() {
            self.text_parts.push(std::mem::take(&mut self.open_text));
            self.part_order
                .push(pb::InferenceAssistantPartKind::Text.into());
        }
    }

    fn push_reasoning_part(&mut self, part: pb::InferenceReasoningPart) -> usize {
        let index = self.reasoning.len();
        self.reasoning.push(part);
        self.part_order
            .push(pb::InferenceAssistantPartKind::Reasoning.into());
        index
    }

    fn reserve_tool_slot(&mut self, index: usize) -> usize {
        let slot = self.tool_slots.len();
        self.tool_slots.push((index, None));
        self.part_order
            .push(pb::InferenceAssistantPartKind::ToolCall.into());
        slot
    }

    fn complete_tool_slot(&mut self, pending: PendingToolCall) {
        self.tool_slots[pending.slot].1 =
            Some(tool_call(pending.call_id, pending.name, &pending.arguments));
    }

    fn drain_buffered_tools(&mut self, send: &mut impl FnMut(pb::InferenceStreamResponse)) {
        use pb::inference_stream_response::Response;

        for part in self.queued_completed_tools.drain(..) {
            send(stream_response(Response::ToolCallPart(part)));
        }
        if self.active_tool.is_some() {
            return;
        }
        let Some((&next_index, pending)) = self
            .pending_tools
            .iter()
            .min_by_key(|(_, pending)| pending.slot)
        else {
            return;
        };
        self.active_tool = Some(next_index);
        send(stream_response(Response::ToolCallPart(tool_call_start(
            next_index,
            pending.call_id.clone(),
            pending.name.clone(),
        ))));
        if !pending.arguments.is_empty() {
            send(stream_response(Response::ToolCallPart(
                tool_call_arguments(
                    next_index,
                    pending.call_id.clone(),
                    pending.arguments.clone(),
                ),
            )));
        }
    }

    fn flush_pending_tools_to_wire(&mut self, send: &mut impl FnMut(pb::InferenceStreamResponse)) {
        use pb::inference_stream_response::Response;

        if let Some(active_index) = self.active_tool.take()
            && let Some(pending) = self.pending_tools.remove(&active_index)
        {
            let end_part = tool_call_end(
                active_index,
                pending.call_id.clone(),
                pending.name.clone(),
                pending.arguments.clone(),
            );
            self.complete_tool_slot(pending);
            send(stream_response(Response::ToolCallPart(end_part)));
        }
        for part in self.queued_completed_tools.drain(..) {
            send(stream_response(Response::ToolCallPart(part)));
        }
        let mut remaining: Vec<(usize, PendingToolCall)> = std::mem::take(&mut self.pending_tools)
            .into_iter()
            .collect();
        remaining.sort_by_key(|(_, pending)| pending.slot);
        for (index, pending) in remaining {
            let end_part = tool_call_end(
                index,
                pending.call_id.clone(),
                pending.name.clone(),
                pending.arguments.clone(),
            );
            self.complete_tool_slot(pending);
            send(stream_response(Response::ToolCallPart(end_part)));
        }
    }

    fn flush_pending_tools(&mut self) {
        self.active_tool = None;
        self.queued_completed_tools.clear();
        for (_, pending) in std::mem::take(&mut self.pending_tools) {
            self.complete_tool_slot(pending);
        }
    }
}

/// Matches Cursor's `isBucketedAssistantPartOrder`: when parts appear strictly
/// in `REASONING* -> TEXT? -> TOOL_CALL*` order, Cursor reconstructs the same
/// sequence without `assistant_part_order` or `assistant_text_parts`.
fn is_bucketed_part_order(order: &[i32]) -> bool {
    let reasoning = i32::from(pb::InferenceAssistantPartKind::Reasoning);
    let text = i32::from(pb::InferenceAssistantPartKind::Text);
    let tool_call = i32::from(pb::InferenceAssistantPartKind::ToolCall);
    let mut previous_rank = 0_u8;
    let mut text_count = 0_usize;
    for &kind in order {
        let rank = if kind == reasoning {
            0
        } else if kind == text {
            text_count += 1;
            if text_count > 1 {
                return false;
            }
            1
        } else if kind == tool_call {
            2
        } else {
            return false;
        };
        if rank < previous_rank {
            return false;
        }
        previous_rank = rank;
    }
    true
}

pub(super) fn stream_response(
    response: pb::inference_stream_response::Response,
) -> pb::InferenceStreamResponse {
    pb::InferenceStreamResponse {
        response: Some(response),
        ..Default::default()
    }
}

fn tool_call_start(index: usize, call_id: String, name: String) -> pb::InferenceToolCallStreamPart {
    pb::InferenceToolCallStreamPart {
        tool_call_id: call_id,
        tool_name: name,
        args: String::new(),
        is_complete: false,
        tool_index: saturating::option_i32_from_usize(index),
        ..Default::default()
    }
}

fn tool_call_arguments(
    index: usize,
    call_id: String,
    delta: String,
) -> pb::InferenceToolCallStreamPart {
    pb::InferenceToolCallStreamPart {
        tool_call_id: call_id,
        tool_name: String::new(),
        args: delta,
        is_complete: false,
        tool_index: saturating::option_i32_from_usize(index),
        ..Default::default()
    }
}

fn tool_call_end(
    index: usize,
    call_id: String,
    name: String,
    arguments: String,
) -> pb::InferenceToolCallStreamPart {
    pb::InferenceToolCallStreamPart {
        tool_call_id: call_id,
        tool_name: name,
        args: arguments,
        is_complete: true,
        tool_index: saturating::option_i32_from_usize(index),
        ..Default::default()
    }
}

fn usage_responses(
    usage: Usage,
    context_window_tokens: Option<u64>,
) -> [pb::InferenceStreamResponse; 2] {
    use pb::inference_stream_response::Response;
    let prompt_tokens = usage.context_input_tokens.or(usage.input_tokens);
    let completion_tokens = usage.output_tokens;
    let total_tokens = usage
        .total_tokens
        .or_else(|| match (prompt_tokens, completion_tokens) {
            (Some(prompt), Some(completion)) => Some(prompt.saturating_add(completion)),
            (Some(prompt), None) => Some(prompt),
            (None, Some(completion)) => Some(completion),
            (None, None) => None,
        });
    [
        stream_response(Response::Usage(pb::InferenceUsageInfo {
            prompt_tokens: saturating::i32_from_u64(prompt_tokens.unwrap_or_default()),
            completion_tokens: saturating::i32_from_u64(completion_tokens.unwrap_or_default()),
            total_tokens: total_tokens.map(saturating::i32_from_u64),
        })),
        stream_response(Response::ExtendedUsage(pb::InferenceExtendedUsageInfo {
            input_tokens: saturating::i32_from_u64(usage.input_tokens.unwrap_or_default()),
            output_tokens: saturating::i32_from_u64(usage.output_tokens.unwrap_or_default()),
            cache_read_tokens: saturating::i32_from_u64(
                usage.cache_read_tokens.unwrap_or_default(),
            ),
            cache_write_tokens: saturating::i32_from_u64(
                usage.cache_write_tokens.unwrap_or_default(),
            ),
            max_tokens: saturating::i32_from_u64(context_window_tokens.unwrap_or_default()),
            reasoning_tokens: usage.reasoning_tokens.map(saturating::i32_from_u64),
        })),
    ]
}

/// A finished tool call in the canonical message's form. Empty arguments or JSON
/// object arguments with lossless `f64` numbers become a `Struct`; objects
/// containing integers past `f64` precision or non-object payloads stay verbatim
/// in `raw_tool_call_args`.
fn tool_call(call_id: String, name: String, arguments: &str) -> pb::InferenceToolCall {
    let (args, raw) = if arguments.trim().is_empty() {
        (Some(prost_types::Struct::default()), None)
    } else if let Some(structured) = try_json_struct_from_str(arguments) {
        (Some(structured), None)
    } else {
        (None, Some(arguments.to_owned()))
    };
    pb::InferenceToolCall {
        tool_call_id: call_id,
        tool_name: name,
        args,
        raw_tool_call_args: raw,
    }
}
