## 结论先行

两份会话的**消息结构完全一致**（system + user(&lt;rules&gt;…) + user(parts+user_query) 三条），差异集中在 **`run_ready` 握手**：upstream 下发了一整套「能力声明 + 模型身份 + prompt/工具形态开关」，本地实现只回了 6 个字段。客户端（3.32.10 的 `daemon.cjs`）是**按 `run_ready` 决定 prompt 形态、工具广告方式、是否压缩请求、是否发时序/事件帧**的，所以下游出现了连锁差异：

```text
run_ready 能力位少（下列是待补的真差距）
  ├─ prompt_model_metadata.feature_flags 非空但缺兜底键 → Await / Task / 空响应重试消失（A6 已补 `J` 基线）
  ├─ 无 accepts_agent_events/tool_call_events → 客户端不上报 trackPromptTokens 等事件
  ├─ 无 first_output_timing / response_info → 客户端自己兜底合成 assistant 消息（丢签名/模型名）
  └─ 无 metric_labels → 埋点缺失

有意不对齐（不是待补项，见 §5）：
  request_compression / delta_invocations+base_seeds / config_fingerprint / thinking_notes
```

**数据来源说明**：仓库根 `local.json`、`up_bidi.json` 都是 0 字节（导出没写出来）。真实抓包在 `~/.cursor-byok-next/cursor-proxy-debugger.db`，我取了同一轮「hello」的两条 `RunInferenceSSE`：

| 会话 | exchange id | 时间 | route | 模型 |
|---|---|---|---|---|
| upstream | 16 | 11:09:16 | `api2.cursor.sh` | `cursor-grok-4.5-high` |
| local | 224 | 11:24:15 | 本地 backend | `plugin:…/dumate/deepseek-v41-flash` |

请求体我用仓库 `protocols/cursor/*.proto` 编译出 descriptor 做了类型化解码（upstream 的 `invoke_model` 是 zstd 压缩的，`zstd -d` 后 81,682 字节）。

---

## 1. 握手 `run_ready`：343 个叶子字段 vs 117

| 项 | upstream (3766B) | local (2430B) |
|---|---|---|
| `resolved_model.built_in_model` | `true` | 缺（false） |
| `resolved_model.parameters` | `effort=high, speed=default` | `context=356k, reasoning=high, fast=false` |
| `routed_model_display_name` | 缺 | `deepseek-v41-flash · 百度搭子 DuMate` |
| `prompt_model_metadata` 叶子字段 | 23 个顶层 + ~100 个 feature_flag | 8 个顶层，0 个 flag |
| `non_file_rules` | 1 条（`使用中文输出结果`） | 缺 |
| `accepts_agent_events` / `accepts_tool_call_events` | true / true | 缺（false） |
| `accepts_client_first_call_timings`(+on_heartbeat) | true / true | 缺 / 缺 |
| `accepts_delta_invocations` | true | 缺（false） |
| `request_compression` | `[ZSTD, GZIP], max_decoded_bytes=16MiB, treatment=100` | 缺（有意：本地链路是 loopback，见 §5） |
| `metric_labels` | 13 项（`mcid=grok-4.5`, `agentMode`, `modelFamily`…） | 缺 |
| `config_fingerprint` | 32B | 缺（有意不对齐，见 §5：只服务 speculative 预写的配置比对，而预写分支要求缓存指纹非空；本地不读 `run_request` 的 19/20、心跳也不回 `accepts_speculative_invocations`，整条链关闭） |
| `thinking_notes` | `gemini-3.5-flash-lite` | 缺（有意不对齐，见 §5：语音通话口播摘要专用 invocation，本地无消费端） |
| `self_summary_flavor` / `_include_transcript` | `xai-compact` / true | **已对齐**（`model_vendor::self_summary_flavor` 按家族派生 `"anthropic-explicit"` / `"openai-compact"` / `"xai-compact"` / `"generic"`，`self_summary_include_transcript = true`） |
| `enable_line_numbers` / `use_sparse_read_line_numbers` | true / true | 缺（false） |
| `loop_nudge` | `min_repetitions=2, min_message_length=10, inject_reminder=true` | 缺 |
| `smart_mode_classifier_*`、`cursor_router_setting` | 有（`mode=true / shadow=false / invoked_files=true`；`"unset"`） | 缺（见 `docs/protocol/cursor-smart-mode-and-semantic-search.md`） |
| `summarization.model` | `gemini-3.7-flash-low`（独立模型） | 主模型 + `is_fallback_to_main_model` |
| `summarization.max_prompt_chars` | 2,800,000 | 996,800（按 356k 窗口缩放） |
| `summarization.background` | 6 个阈值字段全有 | 只有 2 个 percent 阈值 |
| `prompt_model_metadata.vendor/prompt_version/self_identity_name` | `cursor` / `cursor-0226` / `Auto` | `openai` / `latest` / `Cursor`；`vendor` 按插件模型家族折叠（见 §10），`prompt_version` 仅 Haiku 与 Composer/Grok slug 派生为 `haiku` / `cursor-0226`（见 §9.6），`self_identity_name` 是 unified 分支真正生效的自称位（见 §12） |
| `prompt_model_metadata.persona` | `auto`（与 `self_identity_name="Auto"` 配对） | `auto`（常量；`use_dsv3_harness=false` 时客户端不读，见 §12） |
| `prompt_model_metadata.estimated_cache_ttl_ms` | `3600000` | 缺（`Await` 描述走通用回退，见 `docs/protocol/cursor-prompt-model-metadata.md` §11） |
| `prompt_cache_refill.idle_threshold_ms` | 缺 | 缺（空闲后不重放暖缓存） |

对应代码：`apps/desktop/src/loop_service/inference/mod.rs:772`（`run_ready_defaults`）、`:839`（`prompt_model_metadata`）、`loop_service/run_ready.rs:78`（`summarization_config`）。`vendor` 的取值与客户端消费路径见 `docs/protocol/cursor-prompt-model-metadata.md` §10；`summarization` 的字段语义与阈值合成见 `docs/protocol/aiserver-v1.md`「`RunInferenceRunReady.summarization`」。

---

## 2. 请求 `invoke_model`：同一份 prompt 结构，两种形态

`run_request`（BidiAppend）两侧字段几乎相同（仅 `conversation_id`、`requested_model` 不同，本地多回填了 3 个 `parameters`），差别在 `invoke_model`：

| 项 | upstream | local |
|---|---|---|
| 请求体 | `compressed_request`（`RUN_INFERENCE_REQUEST_ENCODING_ZSTD`，`decoded_size=81682`，wire 34,052） | `request`（全量，wire 46,681 gzip / proto 122,600）。**本地有意不压缩**：写方向是 loopback，见 §5 |
| `request_encoding_arm` | `TREATMENT` | 缺 |
| `compaction_trigger` | `window_fraction=0.9` + `reserved_tokens=10000` | 只有 `window_fraction=0.9` |
| messages | 3 条（同结构） | 3 条（同结构） |
| tools | **9** 个 / 14.2KB JSON | **21** 个 / 65.6KB JSON |
| `accepted_unadvertised_tool_names` | 113 | 86 |
| system prompt | 1,817 chars | 9,834 chars |
| 首条 user 消息 | 56,351 chars | 38,911 chars |
| prompt tokens（usage） | 20,082（cache_read 12,416） | 31,196（无 cache） |

`tools` 的形态差异最值得注意：

- upstream：`Shell SendToCall Grep StrReplace Write Read Glob GetDynamicTools CallDynamicTool`；MCP 走 `<dynamic_tools>` + 动态命名空间（`dynamicToolProfile: "final"`）。
- local：`Shell Glob Grep Await Read Delete StrReplace Write EditNotebook TodoWrite ReadLints WebSearch WebFetch GenerateImage XSearch AskQuestion Task GetMcpTools FetchMcpResource SwitchMode CallMcpTool`；MCP 是一等公民静态工具（我们自己的 `mcp_server_catalog` 被原样带进 prompt）。

system prompt 的膨胀是 `compactShellDescription=true` 缺失导致的：客户端 `isReducedSystemPromptEnabled()` 要求该 flag 为 true 且 agentType 为 IDE/CLI，才出精简版；否则把 `<system-communication> <tone_and_style> <tool_calling> <making_code_changes> <task_management> <mode_selection> …` 全渲染出来（本地 9.8KB vs upstream 1.8KB）。

user 消息里 upstream 多出的块：`<user_rules>`（6 条，含 `使用中文输出结果`）、`<available_subagent_types>`、`<available_subagent_models>`、`<dynamic_tools>`、`<dynamic_tool_namespaces>`；本地多出 `<mcp_server_catalog>`、`<mcp_meta_tool_servers>`。前两类由 `non_file_rules` + feature flags 驱动，最后一类正是本地「静态 MCP 工具」路线的产物。

> 注：6 条 `<user_rule>` 里只有 1 条（`使用中文输出结果`）能对得上 upstream 的 `non_file_rules`；其余 5 条是客户端侧 user rules。要精确归因需在同一对话状态下重抓一次，但方向已经清楚：本地 `non_file_rules` 为空是确实的缺口。

另外 `user_query` 前缀：upstream 带 `<timestamp>Wednesday, Dec 2, 2026, 11:09 AM (UTC+8)</timestamp>`，本地没有 —— `userMessageTimestamps` flag 在 upstream 为 true、本地缺省 false。

---

## 3. 响应帧：38 帧 vs 57 帧，语义等级不同

| 帧 | upstream | local | 影响 |
|---|---|---|---|
| `heartbeat` 起手 | index 0 有（先于 run_ready） | 无（有意让 run_ready 第一） | 无 |
| thinking 增量 | `text` + `is_already_summarized=true` | `text` + 块级 `is_already_summarized`（**已对齐**：值与块来源一致） | 客户端 `7764.js` 的 `A$` 按块分类 reasoning；只置 true 而不发 canonical 消息会让摘要段被当原文回放，所以与 `response_info` 一起改 |
| thinking 签名 | 独立帧 `{signature}`，无 `model_name` | 独立帧 `{signature}`（**已对齐**；`model_name` 由 canonical 消息补） | 客户端先按签名落到 reasoning 段，再在回放时按「已摘要 + 签名 + modelName」替换为 `redacted-reasoning` |
| thinking 结束 | 无 `is_final` 帧 | `{is_final:true}` 两个（thinking、text） | 行为差异，但不是错误 |
| `first_output_timing` | 有（`provider_ttft_ms/server_first_output_ms/server_dispatch_ms`） | 无 | 客户端 TTFT 埋点/首流观测走兜底 |
| `invocation_id` | 靠后（usage 前） | 第一帧 | 无（客户端只 resolve promise） |
| `usage` | prompt 20082 / completion 50 / cache_read 12416 / max 256000 | 31196 / 143 / 无 cache / max 356000 | 本地缺 cache 数（provider 未回）、缺 `context_input_tokens`（**proto 也还没有 field 7**） |
| `response_info` | 有：`id、model、created_at、messages[assistant{content, reasoning_parts[{signature, model_name}], model_provider_message_id}]` | **已对齐**（`loop_service/response_info.rs`）：同一事件流累加出 canonical 消息，`invocation_end` 前发出 | 未填 `reasoning_parts.is_redacted`（只在真 redacted 时置 true）；`model_provider_message_id` 留空，本 loop 拿不到 provider 自己的消息 id；空回合不发消息，保留客户端自己的错误处理 |
| `invocation_end` / `end_stream` | 一致 | 一致 | — |

`response_info` 曾是这两侧最实质的差距：客户端优先使用服务端给出的规范化消息（`hasMeaningfulResponseMessageContent(response.messages) && !responseOmitsStreamedToolCall(...)`），只有拿不到才用流缓冲兜底，而那一路会丢 reasoning 签名与消息 id。现已发出 canonical 消息，两轮以上的会话与上游走同一条回放路径。

---

## 4. 客户端已经具备、仓库 proto 还没有的字段（3.32.10）

从 daemon 的 `static $()` 字段表读到的增量：

| 消息 | 新增字段 |
|---|---|
| `InferenceStreamRequest` | 31 `shared_tool_prefix_count` |
| `RunInferenceRunRequest` | 26 `compresses_speculative_invocations`、27 `supports_delta_base_seeds`、28 `prompt_cache_key`、29 `resume_token` |
| `RunInferenceRunReady` | 27 `accepts_delta_base_seeds`、29 `routed_speculation`、30 `silent_slide_notice`、31 `stream_resumption` |
| `RunInferenceHeartbeat` | 4 `resume_result`；`accepts_compressed_speculative_invocations` |
| `RunInferenceServerMessage` / `ClientMessage` | 100 `seq` / `append_seq`（断流续传） |
| `InferenceExtendedUsageInfo` | 7 `context_input_tokens` |

这些是可选的（不启用则客户端走全量/非续传），但 `supports_delta_base_seeds`、`accepts_delta_base_seeds`、`prompt_cache_key`、`seq` 是 upstream 已经在用的路径，后面要接 delta/续传就绕不开。

`invoke_model` 的 `compressed_request` 本地目前是显式拒绝的（`inference/mod.rs:683`：`"RunInference delta or compressed requests are not supported"`）。这条分支保留：本地不广告 `request_compression`，压缩体在本地链路上不可能出现；即便出现也不该被静默接受。取舍理由见 `apps/desktop/docs/RUN_READY_PARITY.md` §C。

---

## 5. 差距清单（按影响排序）

| 级别 | 差距 | 证据 | 落点 |
|---|---|---|---|
| P0 | `run_ready.prompt_model_metadata` 只有 8 个字段，`feature_flags` 全空 → 客户端全量 verbose prompt | 系统 prompt 9,834 vs 1,817 chars；工具 65.6KB vs 14.2KB；prompt tokens 31,196 vs 20,082 | **已对齐形态中性键 + A6 兜底基线**（`prompt_feature_flags()` 25 键；`docs/local_sample.json` 是对齐前抓包） |
| ~~P0~~ | `response_info` 从未发送 | upstream frame 35；客户端兜底 `{id:"",messages:[]}` | **已对齐**（`loop_service/response_info.rs`，`invocation_end` 前发出；空回合不发） |
| ~~P0~~ | thinking 语义缺 `is_already_summarized` / `signature` / `model_name` | upstream frame 2–6 vs local 2–9 | **已对齐**（`ResponseEncoder` 逐帧带块级 `summarized`，canonical 消息补 `signature` / `model_name`） |
| P0 | `non_file_rules` 为空（本地 rules 目录为空，客户端 user rules 也未进 prompt） | upstream `<user_rules>` 6 块；本地 0 块 | `knowledge.rs:264` 只读本地 `rules/` |
| — | `request_compression`（field 19）**有意不对齐**（不是待补项）：upstream `[ZSTD, GZIP]` / `max_decoded_bytes=16MiB` / `treatment_percent=100`，一次 `invoke_model` 81,682 → 34,052 bytes | 压缩省的是公网上行字节；本地写方向是 `BidiAppend` → `127.0.0.1`，压缩只多一次 encode + 一次 decode 与一条请求解析分支。广告后 treatment 臂上每次调用都会命中 `inference/mod.rs:683` 的显式拒绝 | `apps/desktop/docs/RUN_READY_PARITY.md` §C |
| P1 | `summarization` 阈值不全（缺 `unused_tokens_threshold_*`、`require_trigger_threshold_for_mid_loop_persist`、`discard_on_error`），模型复用主模型 | upstream 6 字段 + 独立 flash 模型；本地 2 字段 | `loop_service/run_ready.rs:78`；字段语义见 `docs/protocol/aiserver-v1.md`「`RunInferenceRunReady.summarization`」 |
| P1 | `reasoning_effort` / `effort_level` / `loop_nudge` / `post_tool_reminders` / `enable_semantic_search` / `smart_mode_classifier_*` 未设 → 模型身份位与 Auto 路由相关分支全关（后两组不是 prompt 分支：`enable_semantic_search` 往工具表追加 `SEMANTIC_SEARCH` 并调用未实现的 `RepositoryService`，`smart_mode_classifier_*` 决定工具预检；见 `docs/protocol/cursor-smart-mode-and-semantic-search.md`）。**代际位已对齐**（A7：`is_opus55` 等按稳定模型名派生）；`loop_nudge` 已对齐（A3）；`reasoning_effort` 有意留空 | 见 §1 | `model_vendor.rs` `identity()` |
| P2 | `prompt_model_metadata.estimated_cache_ttl_ms` 未设 → `Await` 工具不按 provider 缓存窗口分档。A6 已把 `disableBackgroundTaskFollowUp` 置成显式 `false`，门控打开，但 TTL 仍留空，走 notify-first 描述的通用 `60–270s` 切片。不影响 prompt 分支，缺省安全 | 见 `docs/protocol/cursor-prompt-model-metadata.md` §11 | `inference/mod.rs` `prompt_model_metadata()` |
| P2 | `run_ready.prompt_cache_refill`（`idle_threshold_ms`）未广告 → 空闲后不重放上一轮暖缓存 | `RunReady` field 25 | `inference/mod.rs:772` |
| P2 | `first_output_timing`、`metric_labels` 缺 | 见 §1 | `inference/mod.rs:772` |
| ~~—~~ | `self_summary_flavor`（21）/ `self_summary_include_transcript`（22） | 客户端四套 handler 与 `xai-compact` 本地 segment 写盘都在 `daemon.cjs` 内执行；**已对齐**：`model_vendor::self_summary_flavor` 按家族发白名单 flavor（Anthropic → `anthropic-explicit`、xAI → `xai-compact`、显式 OpenAI/GPT/o1/o3/o4/Codex → `openai-compact`、其余 → `generic`），并设 `self_summary_include_transcript = true` | `apps/desktop/src/loop_service/model_vendor.rs`、`apps/desktop/src/loop_service/inference/mod.rs`、`docs/protocol/aiserver-v1.md` |
| — | `config_fingerprint`（field 17）**有意不对齐**（不是待补项）：只服务 speculative 预写的配置比对（`RunReadySpeculation` 缓存上一轮 `run_ready`，用指纹作 `cached_config_fingerprint` 提前写 `invoke_model`，真实 `run_ready` 回来再做逐字节比对）。本地不读 `run_request.speculative_invocations` / `cached_config_fingerprint`，心跳也不回 `accepts_speculative_invocations`（`emit_heartbeat` 发空 `RunInferenceHeartbeat`），整条链路关闭；空指纹即关闭，客户端静默走全量。**收益**只覆盖「写 `run_request` → 收 `run_ready`」这段（本机实测 ≈97 ms / ≈283 ms，含客户端自身 prompt 组装；provider TTFT ≈630 ms 不受影响），且 `non_file_rules` / `summarization` / 路由名任一变化都会触发 attempt 0 的 immediate retry（见 `docs/protocol/aiserver-v1.md`「`config_fingerprint`（field 17）」） | `docs/protocol/aiserver-v1.md`「`config_fingerprint`（field 17）」；`apps/desktop/docs/RUN_READY_PARITY.md` §C |
| — | `thinking_notes`（field 20）**有意不对齐**（不是待补项）：只服务语音通话的口播摘要，客户端把 sealed reasoning 攒到 ≥40 字符、每 5s 至多一次、`maxTokens=60`、3s 超时，用 `purpose=THINKING_NOTE` 发独立 invocation，结果截到 200 字符念给用户 | 本地无语音消费端且 `start_invocation` 不读 `purpose`；广告后每 5s 一次真实 provider 调用（插件模型按主模型计价）、产出无人消费，任一次失败即整轮静默 | `docs/protocol/aiserver-v1.md`「`RunInferenceRunReady`」；`apps/desktop/docs/RUN_READY_PARITY.md` §C |
| P2 | `accepts_agent_events` / `accepts_tool_call_events` 未开 → 无 `trackPromptTokens` 等事件（`accepts_delta_invocations` 已按 §C 定为有意不对齐，不再是差距） | upstream BidiAppend 有 2 条 `agent_event` + `client_heartbeat`；本地只有 `invoke_model` + `finish_run` | `inference/mod.rs:772` |
| — | `accepts_tool_call_events` **有意保持关闭**（不是待补项）：批次只在服务端统计用，本地 handler 不读，开了每次 `invoke_model` / `finish_run` 只多带明文批次字节 | 关掉完全静默，无 warn、无错误码 | `docs/protocol/aiserver-v1.md`「`accepts_tool_call_events`（field 15）」 |
| — | `accepts_client_first_call_timings` / `_on_heartbeat` **有意保持关闭**（不是待补项）：两端 handler 都不读时序；开 23 还会多一条带 26 字段时序的心跳帧（不受 field 7 控制） | 关掉完全静默；本仓库不返回 `x-cursor-agent-transport-mode`，所以 http1 不会自动挡住 16 | `docs/protocol/aiserver-v1.md`「`accepts_client_first_call_timings`（field 16 / 23）」 |
| P2 | proto 落后客户端一版（§4） | daemon `static $()` | `protocols/cursor/run_inference.proto`；对齐取舍见 `apps/desktop/docs/RUN_READY_PARITY.md` |
| ~~P3~~ | `agent_mode_configs[0].switch_mode_tool_config.target_modes`：本地 `["agent","chat","plan","debug","multitask"]`，upstream `["plan","agent"]` | 见 §1 | **已对齐**（`loop_service/handshake.rs` `agent_mode_configs()`，见 `docs/protocol/cursor-prompt-model-metadata.md` §8） |

---

## 6. 补齐时的两个约束

逐字段的「补 / 不补」清单与落地顺序见 `apps/desktop/docs/RUN_READY_PARITY.md`；本节只留两项全局约束。

1. **`feature_flags` 是「产品形态」开关，不是越多越好**。`compactShellDescription` 只对 IDE/CLI 本地 agent 生效。`dynamicToolProfile: "final"` **已开**：客户端把 MCP 从静态工具改成 `<dynamic_tools>` + `CallDynamicTool`（执行在客户端，本 loop 只广告该位）。A6 已把 `MANAGED_LOCAL_FEATURE_FLAGS` 兜底基线显式下发：非空 map 不与 `J` 合并，缺键会让 Await / Task / 空响应重试静默消失。`userMessageTimestamps` 会往每条 user 消息插 `<timestamp>`，仍未开。其余不能整包抄 upstream 的 grok 配置。注意它同时是 `promptConfig` 的开关：`feature_flags` 为空时客户端不构造 `promptConfig`，`enable_line_numbers` / `use_sparse_read_line_numbers` / `loop_nudge` 写了也不生效。
2. **这些字段都在 prompt 前缀里**，`docs/protocol/cursor-prompt-model-metadata.md` 已经写明派生规则只能依赖稳定的模型配置，不能按请求/回合变化，否则 prefix cache 失效；本地目前 `run_ready` 每 run 一次、天然稳定，补字段时保持这个性质。

如果需要，我可以把这份对照（附解码脚本与帧级证据）整理进 `docs/protocol/` 的对应文件，再按 P0→P1 拆成可执行的改动。