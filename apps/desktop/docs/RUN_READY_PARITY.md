# RunReady 对齐上游：字段取舍与落地顺序

对照对象：同一轮「hello」的 `upstream` 与 `local` 抓包（`docs/up_sample.json` / `docs/local_sample.json`），逐帧分析见 `docs/diff.md`。
协议语义见 `docs/protocol/aiserver-v1.md`（`accepts_*` 位、`summarization`）与 `docs/protocol/cursor-prompt-model-metadata.md`（模型身份位、`agent_mode_configs`）、`docs/protocol/cursor-smart-mode-and-semantic-search.md`（执行策略位）。

本文只回答一件事：**upstream 有值、本地缺的字段里，哪些值得补，按什么顺序补。** 不重复字段语义，也不记录已对齐项。

## 判定标准

四个问题全部为「是」才进对齐清单：

1. **客户端真的读吗**：`run_ready` 里大量字段只被构造与拷贝、没有语义读取点（例：`resolved_model.built_in_model` 在 `121.js` 只出现在 `Ne`/`Oe`/`Ue` 的字段拷贝里，`7764.js` 零命中）。
2. **upstream 有值吗**：`docs/up_sample.json:23-831` 里没有出现的字段，本地补了也只是猜测（`reasoning_effort` / `effort_level` / `post_tool_reminders` / `progress_reminder_threshold` / `long_reasoning_reminder` / `supports_assistant_message_prefill` 均属此类）。
3. **本地有前提吗**：需要后端能力的字段（独立小模型、语义索引）必须先有实现，广告字段本身不产生能力。
4. **在这条链路上有收益吗**：本地 loop 的写方向是 `BidiAppend` → `127.0.0.1`，客户端与服务端同机；只优化公网传输的字段（压缩、增量重发、断流续传）落地后不改变任何可观测结果，只多一条解析分支和 CPU。这类字段判为不对齐。

证据版本：Cursor `3.32.10`，`extensions/cursor-agent-host/dist/{121.js,7764.js,main.js}` 与 `.../agent-host-daemon/dist/bin/daemon.cjs`。

## 落点映射

```text
protocols/cursor/run_inference.proto
├── InferenceExtendedUsageInfo            :194-201   ← context_input_tokens (field 7) 待补
└── RunInferencePromptModelMetadata       :682-743   ← enable_line_numbers / use_sparse_read_line_numbers / loop_nudge 已写

apps/desktop/src/loop_service/
├── inference/
│   ├── mod.rs
│   │   ├── begin()                        Local/Upstream 路由
│   │   ├── run_ready_defaults()           能力位
│   │   ├── prompt_model_metadata()        prompt/工具形态与渲染选项（feature_flags 见 run_ready.rs）
│   │   ├── model_responses()              一条事件 → 一个 wire 帧，并交给累加器
│   │   ├── wire_response()                ModelEvent → InferenceStreamResponse（thinking 逐帧带 summarized）
│   │   └── usage_responses()              Usage → usage + extended_usage 两帧
│   └── tests.rs                           需 `run_setup` / `InferenceService` 的用例（与 mod.rs 分文件，守 long-file）
├── response_info.rs                      canonical assistant 消息（content / tool_calls / reasoning_parts）
├── run_ready.rs                          prompt_feature_flags() / summarization_config() / subagent_model_config()（自 inference 抽出，守 long-file）
├── handshake.rs                          agent_mode_configs（已对齐）
└── model_vendor.rs                       vendor / prompt_version 折叠（不动）

apps/desktop/src/model/inference.rs        Usage 结构，已含 context_input_tokens
apps/desktop/src/provider.rs               ModelEvent（thinking / signature / usage）
```

注意 `feature_flags` 是上面 `prompt_model_metadata()` 那几位能否生效的**前置开关**（见 A2），它的键集决定 `promptConfig` 是否存在。

## A. 建议对齐

> 状态：`feature_flags` 与 A1/A2/A3（`run_ready` 侧）已落地，A4（proto + 输出编码）仍待补，A5 已落地（thinking 块级「已摘要」+ canonical `response_info`），`self_summary_flavor` / `self_summary_include_transcript` 已落地（`model_vendor::self_summary_flavor` + `run_ready_defaults`）。已下发：5 个形态中性 bool + `dynamicToolProfile: "final"`（`prompt_feature_flags()`）、`enable_line_numbers=true` / `use_sparse_read_line_numbers=true`、`loop_nudge 2/10/true`、`summarization.background` 的绝对阈值 + `require_trigger_threshold_for_mid_loop_persist` + `discard_on_error`、`self_summary_flavor` + `self_summary_include_transcript=true`。`userMessageTimestamps` / `disableBackgroundTaskFollowUp` 仍不进对齐。

| # | 字段 | upstream | 本地 | 客户端行为 | 改动面 |
|---|---|---|---|---|---|
| A1 | `summarization.background` 的 4 个字段 | 全 6 字段 | 已补：绝对阈值 10_000 + 2 个 percent + 2 个布尔 | 压缩起跑/并入阈值 | `summarization_config()` + `summarizationGrowthGuard` flag |
| A2 | `enable_line_numbers` (41) / `use_sparse_read_line_numbers` (42) | true / true | 已补 `true / true` | Read 与附件内容的行号渲染 | `prompt_model_metadata()` + 非空 feature_flags |
| A3 | `loop_nudge` (37) | `2 / 10 / true` | 已补 `2 / 10 / true` | 重复消息提醒 middleware | `prompt_model_metadata()` |
| A4 | `extended_usage.context_input_tokens` (7) | 客户端消费 | proto 未声明、未发 | 压缩阈值的「已用」分母 | proto + `usage_responses()` |
| A5 | `response_info` + thinking 的 `is_already_summarized` / `signature` / `model_name` | 有 | 已补：块级 `summarized` + canonical 消息（`response_info.rs`） | 规范化消息与 reasoning 回放 | `wire_response()` / `response_info.rs` |

### A1 `summarization.background`

```text
落地前（loop_service/run_ready.rs，summarization_config()）
  unused_percent_tokens_threshold_to_start   = 0.1
  unused_percent_tokens_threshold_to_persist = 0.1

现已补成
  unused_tokens_threshold_to_start           = 10_000
  unused_percent_tokens_threshold_to_start   = 0.1
  unused_tokens_threshold_to_persist         = 10_000
  unused_percent_tokens_threshold_to_persist = 0.1
  require_trigger_threshold_for_mid_loop_persist = true
  discard_on_error = true
```

- 缺 `unused_tokens_*` 只在小窗口显形：32k 窗口下 upstream 68.75% 已用就起跑，本地要等到 90%。（已补 10_000 后本地同 upstream）
- 此前 `require_trigger_threshold_for_mid_loop_persist=false` 让回合中途「后台一跑完就换上下文」，不再回看 start 阈值；已改为 `true`。
- 此前 `discard_on_error=false` 让总结失败落 placeholder，`WaitForCompletion` 模式下抛错；已改为 `true`，与 upstream 一致静默保留压缩前上下文。
- 不产生行为风险：这些都是客户端自己的判定参数，本地仍按普通 completion 服务 `purpose=CONTEXT_SUMMARIZATION`。
- `summarization.model` 与 `max_prompt_chars` **不动**：没有独立小模型；`is_fallback_to_main_model=true` 的三处派生（`maxPromptChars` / `serverSwitchesSummarizer` / `maxOutputTokens`）已经自洽，缩放公式与客户端 `he()` 常量一致。

### A2 `enable_line_numbers` / `use_sparse_read_line_numbers`

客户端把 `prompt_model_metadata` 变成 `promptConfig`，再用它构造 `formattingOptions`：

```text
121.js  v(e,t,c,n) → promptConfig {
    enableLineNumbers:      e.enableLineNumbers,           // field 41，落地前 false，现已发 true
    useSparseReadLineNumbers: e.useSparseReadLineNumbers,   // field 42，落地前 false，现已发 true
  }
  ↓
formattingOptions = a$1(modelInfo, { enableLineNumbers: promptConfig?.enableLineNumbers ?? true,
                                     useSparseReadLineNumbers: promptConfig?.useSparseReadLineNumbers ?? false })
  ↓
El(...) 渲染 Read 结果与 <code_selection>/<attached_files> 内容
  ├─ enableLineNumbers=false ⇒ 正文不带 `   12|` 前缀
  └─ useSparseReadLineNumbers=true ⇒ sparseLineNumbers=10（每 10 行一个行号）
```

`feature_flags` 是 gating 开关，不是可有可无的补充：`121.js` 的 `f()` 只有在 `Object.keys(featureFlags).length > 0` 时才构造 `promptConfig`，否则整体 `undefined`，并记一条 warn `run_ready carried no evaluated feature flags`。此前本地没有 `feature_flags`（`docs/local_sample.json:31-75`），走的是「`promptConfig` 缺席 ⇒ 客户端默认 `enableLineNumbers=true / useSparseReadLineNumbers=false`」；现已随 `compactShellDescription` 一起下发非空 `feature_flags`，`promptConfig` 生效，故必须同时把 41/42 显式写成 `true/true`（否则 line numbers 会被剥掉）。

两个候选走法：

| 走法 | 效果 |
|---|---|
| 只设 41/42 | 不生效：`featureFlags` 仍空，`promptConfig` 仍是 `undefined`，客户端继续用默认 `true/false`（即只差 sparse 一项） |
| 同时设 41/42 与一个已识别的 feature flag | `promptConfig` 才生效，取值变成 `true / true` |

所以 A2 的实际改动是「补 41/42 + 挑一个客户端认识的 flag」，而不是只写两个布尔。这与 §C 里「`feature_flags` 不整包抄」并不矛盾：只需要一个能通过 `sdw` 白名单的键（如 `compactShellDescription`，它同时解决 prompt 膨胀）。逐键分级、读取点证据与 pinned fallback 常量集见 `docs/protocol/cursor-feature-flags.md`。

Read 工具 schema 里的 `include_line_numbers` 参数来自 `props.enableReadFileLineNumbersArg`（`7764.js` `createReadTool`），**不受**字段 41/42 控制；对齐的是 Read 结果渲染与附件内容，不改工具参数形状。

### A3 `loop_nudge`

```text
7764.js  void 0!==e.loopNudge && n.push(<loop-nudge middleware>)
         middleware: 同一条 assistant 文本重复 ≥ minRepetitions 次、单条 ≥ minMessageLength 字符时注入提醒
```

缺省 = 这层 middleware 不装。长回合里模型原地重读同一文件时，本地没有任何外部纠正，upstream 有。取值照抄 `2 / 10 / true`（`docs/up_sample.json:584-588`）。**现已随非空 `promptConfig` 一起下发。**

`progress_reminder_threshold` / `post_tool_reminders` / `long_reasoning_reminder` 同属这层 middleware 家族，但 upstream 没下发对应值，**不进本次对齐**（判定标准第 2 条）。

### A4 `extended_usage.context_input_tokens`

```text
本地 Usage（model/inference.rs:123-137）已经有 context_input_tokens：
  适配器按 provider 区分：Anthropic input + cache_read（anthropic.rs:293-305）、
  Responses / Chat 的 input_tokens 直通

usage_responses（inference/mod.rs:1180-1214）只用它算 prompt_tokens，
  extended_usage 帧里没有这个位 —— 因为仓库 proto 没声明
```

客户端压缩阈值用 `extendedUsage.contextInputTokens ?? inputTokens` 作「已用」，`maxTokens` 作分母（`121.js` `resolveExtendedUsage`）。有缓存命中时 `input_tokens` 会低估上下文占用，压缩比上游晚触发。这是**proto 落后 + 编码器丢字段**两件事：

1. `protocols/cursor/run_inference.proto:194-201` 补 `optional int32 context_input_tokens = 7;`（`aiserver_v1.proto:25955-25963` 已有，可作为对照）；
2. `usage_responses` 写入 `usage.context_input_tokens`。

### A5 `response_info` 与 thinking 语义

原状：`single_response()` 把 thinking 帧全部映射成「未摘要」，且从不发 `response_info`。现已按来源落地：

```text
thinking 的「已摘要」是块级属性，不是常量
  Anthropic  display: "summarized"（唯一请求形态）      → summarized=true
  Responses  reasoning_summary_text.*（摘要）          → summarized=true
             reasoning_text.*（原始推理）               → summarized=false
  Chat       reasoning_content / reasoning（原始思维链）→ summarized=false
  插件 SDK   thinking-start.summarized（缺省 false）     → 由插件自报

每帧都按同一块带 `is_already_summarized`（delta / end / signature；start 是边界标记，
  不发帧——上游也不发，空 thinking 帧会在客户端变成一段空 reasoning）
  ⇒ 客户端 protoResponseToStreamParts → providerOptions.cursor.isAlreadySummarizedThinking
  ⇒ 7764.js A$：已摘要 + 签名 + model_name 三者齐 ⇒ 回放 redacted-reasoning，否则保留原文
```

`response_info` 由 `loop_service/response_info.rs` 在同一事件流上累加，`invocation_end` 之前发出：助手消息带 `content`、`tool_calls`、`reasoning_parts`（`text`/`signature`/`redacted_data`/`model_name`），空回合（只有 usage 或出错）不发，避免顶掉客户端自己的错误处理。`model_provider_message_id` **留空**：本 loop 拿不到 provider 自己的消息 id，编一个会被当成真的回灌。

`is_already_summarized` 与 `response_info` 各自负责一段，不能互相替代：

- **流内的 flag** 只在客户端用「流缓冲」重建历史时才生效（`A$` 把已摘要 + 签名 + modelName 的 reasoning 换成 `redacted-reasoning`），另外它让客户的推理循环检测跳过这段文本（`7764.js`：`!isAlreadySummarizedThinking` 才跑 detector）。canonical 消息里的 `reasoning_parts` 没有对应的「已摘要」位，proto 只有 `is_redacted`。
- **`response_info`** 决定历史记录本身：客户端优先采用它给出的消息，签名、`model_name`、消息 id 只在这里才保得住；没有它，客户端退回 `{id:"",messages:[]}` 加流缓冲。
- 两者都缺时，摘要段既没有签名可用、也进不了历史；只补 flag 时签名靠流缓冲拼，容易在工具调用/分段边界丢；只补 canonical 消息时一切正常，只是少了那两处客户端本地判定。所以 canonical 消息是必要的，flag 是让流内语义与上游一致的补充。

`project.rs` 的回放不变：它按 `reasoning_parts.signature` 重建 Anthropic `thinking` block，与客户端「已摘要」的分类互不冲突——它们描述同一段 reasoning 的两种视图（provider 报文 / 客户端历史）。

这一条不改 `run_ready`，只改输出编码；语义与字段定义见 `docs/protocol/aiserver-v1.md`「`InferenceStreamResponse`」。

## B. 客户端行为开关（不产出能力，保持关闭）

### B1 `accepts_client_first_call_timings` (16 / 23)

upstream true/true。客户端只把它当埋点上报入口（`121.js` `clientFirstCallTimings`），两端 handler 都不读时序，开 23 还会每 5s 多带一条 26 字段的心跳帧。除非做 parity 对比，否则保持关闭（`docs/diff.md` §5 已记为「有意关闭」）。

### B2 `accepts_agent_events` (8)

upstream true。本地不开时客户端只多记一条 warn 并丢弃全部 `agent_event`，模型输出不变；唯一副作用是 `caller_records_classifier_call` 保持 false，与本仓库不接管 `ClassifyAgentAutoReview` 自洽。可开以消 warn，无功能收益（详见 `docs/protocol/aiserver-v1.md`「field 8」）。

## C. 不对齐（upstream 有值）

| 字段 | upstream | 不对齐的原因 |
|---|---|---|
| `summarization.model` | `gemini-3.7-flash-low` | 本地没有独立总结模型；`is_fallback_to_main_model` 的三处派生已覆盖 |
| `summarization.max_prompt_chars` | 2,800,000 显式 | 本地按窗口缩放，同一公式在 356k/256k 更收敛；官方是显式覆盖，不是必须照抄 |
| `prompt_model_metadata.vendor` / `prompt_version` / `self_identity_name` / `persona` | `cursor` / `cursor-0226` / `Auto` / `auto` | 一改就切到 Cursor 的 DSV3/Composer prompt、PascalCase MCP 工具名与 Matterhorn 规则（`docs/protocol/cursor-prompt-model-metadata.md` §9/§10）。本地按模型家族折叠，见 `LOCAL_LOOP.md` §36/§37 |
| `feature_flags`（178 个） | 满配 | **已对齐 5 个形态中性 bool + `dynamicToolProfile:"final"`**（见 §A，`prompt_feature_flags()`）。`userMessageTimestamps` 仍会往每条 user 消息插时间戳，属产品形态、未开。其余分级与证据见 `docs/protocol/cursor-feature-flags.md`、`docs/diff.md` §6 |
| `estimated_cache_ttl_ms` | 3,600,000 | 只在 `disableBackgroundTaskFollowUp === false` 时被读；还必须与 `plugins/adapters/` 实际发的 `cache_control` 一致（当前 Anthropic 只发 `ephemeral`），填 1h 会说谎 |
| `metric_labels` (12) | 13 项 | 只并进客户端自己的 metrics（`121.js` `fe.ct(f,{...metricLabels, transport_mode})`），不进 prompt、不改行为 |
| `config_fingerprint` (17) | 32B | **有意不对齐**：它是 `run_ready` 的配置版本号，只给 speculative 预写用——客户端把上一轮的 `run_ready` 缓存住，下一轮带 `speculative_invocations=true` + `cached_config_fingerprint` 在握手前预写 `invoke_model`，真实 `run_ready` 回来后再用 `sameSpeculatedRunReady` 逐字节比对（两边指纹都非空时**只**比指纹），不一致即 `RunInferenceSpeculationMissError` → attempt 0 立即重试。预写分支要求缓存指纹非空，所以服务端不填 17 就等于关闭整条链：本地正是如此（不读 `run_request` 的 19/20，心跳回空 `RunInferenceHeartbeat`，不回 `accepts_speculative_invocations`），客户端静默退到 `await ready2` 全量路径。**收益测算**：它只能省「客户端写 `run_request` → 收到 `run_ready`」这一段，本机实测该间隔 ≈97 ms（首轮）/ ≈283 ms（次轮，含客户端自己组装 prompt）；而 provider TTFT 约 630 ms 一分不少。且 `run_ready` 里的 `non_file_rules`（读盘）/ `summarization`（随窗口）/ `routed_model_display_name`（随解析出的模型）任一变化都会让下一轮 miss，客户端对 attempt 0 的处置是 immediate retry ⇒ 可能净负。详见 `docs/protocol/aiserver-v1.md`「`config_fingerprint`（field 17）」的「补上能省多少」 |
| `thinking_notes` (20) | `gemini-3.5-flash-lite` | **有意不对齐**：该字段只服务语音通话的「口播摘要」——`7764.js` `ThinkingNotes` 把 agent 的 sealed reasoning 攒到 ≥40 字符、每 5s 至多一次、`maxTokens=60`、3s 超时，用 `purpose=THINKING_NOTE` 发一条独立 invocation，结果截到 200 字符念给用户。本地没有语音通话消费端，`start_invocation` 也不读 `purpose`；广告后客户端会每 5s 发起一次真实 provider 调用（插件模型无 flash 档，按主模型计价），产出无人消费，且任一次失败即 `memory.stopped` 使整轮静默 |
| `accepts_delta_invocations` (18) | true | **有意不对齐**：需要 `delta_base` / seed / `prompt_cache_key` 整条链，省的是「每轮重发前缀」的**上行字节**；本地写方向是 loopback，全量重发没有可观测代价。与压缩请求一起在 `inference/mod.rs:669-685` 被拒 |
| `request_compression` (19) | `[ZSTD, GZIP]` / `max_decoded_bytes=16MiB` / `treatment_percent=100` | **有意不对齐**：压缩省的是**上行网络字节**（一次 `invoke_model` 81,682 → 34,052），而本地 loop 的写方向是 `BidiAppend` 打到 `127.0.0.1`，握手与 `invoke_model` 都在同机内存里，压缩只换来一次 encode + 一次 decode 的 CPU 与一条新的请求解析分支。客户端分臂 `sha256("run_inference_request_compression:" + requestId) % 100 < treatment_percent`，广告后 treatment 臂上每次调用都走压缩体，`inference/mod.rs:683` 会全部失败，所以「先解码器、再广告」是硬顺序，而解码器在这里没有收益。上游需要它是为了跨公网降低 RTT 与带宽 |
| `accepts_tool_call_events` (15) | true | 已定稿保持 false：本地 handler 不读批次，开了只撑大帧体（`docs/protocol/aiserver-v1.md`「field 15」） |
| `resolved_model.built_in_model` | true | 全 bundle 只出现构造与逐字段拷贝，无语义读取点 |
| `prompt_cache_refill` (25) | 缺 | upstream 也没广告，不是差距 |

## D. 上游没给值、本地也缺的一组

`reasoning_effort` (30) / `effort_level` (39) / `progress_reminder_threshold` (38) / `post_tool_reminders` (51) / `long_reasoning_reminder` (53) / `supports_assistant_message_prefill` (40) 只被 `docs/diff.md` §5 与 `loop_nudge` 列在一起，但 `docs/up_sample.json` 里没有对应值。其中 `effort_level` 会装一层 middleware 改写每轮请求（`7764.js` `effort-level-middleware`），`long_reasoning_reminder` 需要 `arm` / `threshold_tokens` / `reminder_text` 三件套。

这组不是 parity 项，是「本仓库要不要引入该产品行为」。要动必须先确定文案与阈值，再单独成文。

## 落地顺序

```text
① summarization_config()          run_ready.rs:78-102      仅 4 个布尔/阈值字段 + 1 个测试    ✓ 已落地
② feature flag（1 个）+ prompt_model_metadata() inference/mod.rs:839-889                ✓ 已落地
                                              非空 feature_flags（6 键，含 `dynamicToolProfile:"final"`）+ line numbers ×2 + loop_nudge
③ proto field 7 + usage_responses run_inference.proto:194-201 / inference/mod.rs:1180-1214   待补
④ 输出编码：thinking 块级 summarized + response_info（不碰握手）                   ✓ 已落地
   `wire_response()` + `loop_service/response_info.rs`；`ModelEvent::ThinkingStart { summarized }`
```

不进落地顺序的三项（已定稿不对齐，§C 有完整理由）：`thinking_notes`（field 20，语音口播专用，本地无消费端）、`config_fingerprint`（field 17，speculative 预写专用，本地不启用预写）、`request_compression`（field 19，省的是上行字节，本地写方向是 loopback）。`accepts_delta_invocations`（field 18）同理：省的是每轮重发前缀的上行字节，同机无收益，且需要 `delta_base` / seed / `prompt_cache_key` 整条链。`self_summary_flavor` + `self_summary_include_transcript`（field 21/22）已由 `model_vendor::self_summary_flavor` 与 `run_ready_defaults` 对齐（segment 写盘在客户端本地执行，见 `docs/protocol/aiserver-v1.md`）。

①② 互不依赖，都只动 `run_ready`；③ 需要先改 proto（`build.rs` 从 `protocols/cursor/run_inference.proto` 编译，`aiserver_v1.proto` 不整包编译，所以改的是 run_inference 那份）。④ 影响历史回放，改动面最大，放在最后。

每步完成后同步更新 `docs/diff.md` §1 与 §5 的对应行，并把 `local_sample.json` 里被对齐的差异标为已对齐。

## 验证

```sh
cd apps/desktop
nsh check && nsh test
cargo test -p nsh-app-cursor-byok-next --lib summarization
cargo test -p nsh-app-cursor-byok-next --lib prompt_model_metadata
cargo test -p nsh-app-cursor-byok-next --lib usage

# 输出编码（A5）
cargo test -p nsh-app-cursor-byok-next --lib thinking_frames
cargo test -p nsh-app-cursor-byok-next --lib raw_reasoning
cargo test -p nsh-app-cursor-byok-next --lib canonical

# 抓包对照：同一轮 hello 的 run_ready 帧
# ~/.cursor-byok-next/cursor-proxy-debugger.db，比较 summarization.background /
# prompt_model_metadata.enable_line_numbers / extended_usage.context_input_tokens
# 以及 invocation 末尾的 response_info 帧
```

现有断言可用于锁定不回退：`summarization_uses_the_resolved_model_identity`、`prompt_model_metadata_never_claims_a_composer_family`、`prompt_model_metadata_advertises_the_run_ready_flags`、`agent_mode_configs_match_the_official_handshake`、`run_ready_never_advertises_compression_delta_or_refill`（锁定 §C 的五项「有意不对齐」不被顺手补上；用例里带 `supports_delta_invocations` / `speculative_invocations` 也不广告 `request_compression` / `accepts_delta_invocations` / `prompt_cache_refill` / `config_fingerprint` / `thinking_notes`）、`self_summary_flavors_follow_the_client_compaction_handlers` 与 `run_ready_advertises_allowlisted_self_summary_flavor_and_transcript`（锁定 `self_summary_flavor` + `self_summary_include_transcript`）。A5 的锁定项：`thinking_frames_carry_the_blocks_summarized_flag`（同一块的每一帧都带同一个值）、`raw_reasoning_is_not_marked_as_summarized`（Chat / `reasoning_text` 不得自称摘要）、`the_canonical_message_keeps_the_signed_reasoning_part`（签名与 `model_name` 进 canonical 消息）、`an_empty_invocation_sends_no_canonical_message`（空回合不发消息）、`canonical_tool_calls_keep_object_and_raw_arguments`（对象参数 → `Struct`，非对象保持原文）。

## 未确认

- `enable_line_numbers` 对 `<user_rules>` / skill catalog 之类非文件段落是否也有影响，只验证了 Read 结果与 `<code_selection>` / `<attached_files>` 的渲染路径。
- `loop_nudge` 注入的提醒文本与重复判定窗口（是否跨 tool result 计数）未逐行确认，只知道 middleware 只在 `minRepetitions` 命中时追加一条消息。
- `response_info` 的消息选择点：`7764.js` 的 `b.messages.some(...) && !responseOmitsStreamedToolCall(...)` 分支已读通，但 `hasMeaningfulResponseMessageContent` 的判定细节未逐行确认；空回合不发消息是据此推得的保守取法。
- `assistant_part_order` / `assistant_text_parts` 目前留空：客户端对空数组的结论是「不校验分段」并按整段文本处理，与逐块重建等价；若将来上游开始下发多段文本，这两位要同步补齐。