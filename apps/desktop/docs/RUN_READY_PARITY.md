# RunReady 对齐上游：字段取舍与落地顺序

对照对象：同一轮「hello」的 `upstream` 与 `local` 抓包（`docs/up_sample.json` / `docs/local_sample.json`），逐帧分析见 `docs/diff.md`。
协议语义见 `docs/protocol/aiserver-v1.md`（`accepts_*` 位、`summarization`）与 `docs/protocol/cursor-prompt-model-metadata.md`（模型身份位、`agent_mode_configs`）、`docs/protocol/cursor-smart-mode-and-semantic-search.md`（执行策略位）。

本文只回答一件事：**upstream 有值、本地缺的字段里，哪些值得补，按什么顺序补。** 不重复字段语义，也不记录已对齐项。

## 判定标准

三个问题全部为「是」才进对齐清单：

1. **客户端真的读吗**：`run_ready` 里大量字段只被构造与拷贝、没有语义读取点（例：`resolved_model.built_in_model` 在 `121.js` 只出现在 `Ne`/`Oe`/`Ue` 的字段拷贝里，`7764.js` 零命中）。
2. **upstream 有值吗**：`docs/up_sample.json:23-831` 里没有出现的字段，本地补了也只是猜测（`reasoning_effort` / `effort_level` / `post_tool_reminders` / `progress_reminder_threshold` / `long_reasoning_reminder` / `supports_assistant_message_prefill` 均属此类）。
3. **本地有前提吗**：需要后端能力的字段（压缩解码、独立小模型、语义索引）必须先有实现，广告字段本身不产生能力。

证据版本：Cursor `3.32.10`，`extensions/cursor-agent-host/dist/{121.js,7764.js,main.js}` 与 `.../agent-host-daemon/dist/bin/daemon.cjs`。

## 落点映射

```text
protocols/cursor/run_inference.proto
├── InferenceExtendedUsageInfo            :194-201   ← context_input_tokens (field 7) 待补
└── RunInferencePromptModelMetadata       :682-743   ← enable_line_numbers / use_sparse_read_line_numbers / loop_nudge 已写

apps/desktop/src/loop_service/
├── inference.rs
│   ├── run_ready_defaults()              能力位
│   ├── prompt_model_metadata()           prompt/工具形态与渲染选项（feature_flags 见 run_ready.rs）
│   ├── single_response()                 ModelEvent → InferenceStreamResponse
│   └── usage_responses()                 Usage → usage + extended_usage 两帧
├── run_ready.rs                          prompt_feature_flags() / summarization_config() / subagent_model_config()（自 inference.rs 抽出，守 long-file）
├── handshake.rs                          agent_mode_configs（已对齐）
└── model_vendor.rs                       vendor / prompt_version 折叠（不动）

apps/desktop/src/model/inference.rs        Usage 结构，已含 context_input_tokens
apps/desktop/src/provider.rs               ModelEvent（thinking / signature / usage）
```

注意 `feature_flags` 是上面 `prompt_model_metadata()` 那几位能否生效的**前置开关**（见 A2），它的键集决定 `promptConfig` 是否存在。

## A. 建议对齐

> 状态：`feature_flags` 与 A1/A2/A3（`run_ready` 侧）已落地，A4/A5（proto + 输出编码）仍待补。已下发：5 个形态中性 flag（`prompt_feature_flags()`）、`enable_line_numbers=true` / `use_sparse_read_line_numbers=true`、`loop_nudge 2/10/true`、`summarization.background` 的绝对阈值 + `require_trigger_threshold_for_mid_loop_persist` + `discard_on_error`。`dynamicToolProfile` / `userMessageTimestamps` / `disableBackgroundTaskFollowUp` 仍不进对齐。

| # | 字段 | upstream | 本地 | 客户端行为 | 改动面 |
|---|---|---|---|---|---|
| A1 | `summarization.background` 的 4 个字段 | 全 6 字段 | 已补：绝对阈值 10_000 + 2 个 percent + 2 个布尔 | 压缩起跑/并入阈值 | `summarization_config()` + `summarizationGrowthGuard` flag |
| A2 | `enable_line_numbers` (41) / `use_sparse_read_line_numbers` (42) | true / true | 已补 `true / true` | Read 与附件内容的行号渲染 | `prompt_model_metadata()` + 非空 feature_flags |
| A3 | `loop_nudge` (37) | `2 / 10 / true` | 已补 `2 / 10 / true` | 重复消息提醒 middleware | `prompt_model_metadata()` |
| A4 | `extended_usage.context_input_tokens` (7) | 客户端消费 | proto 未声明、未发 | 压缩阈值的「已用」分母 | proto + `usage_responses()` |
| A5 | `response_info` + thinking 的 `is_already_summarized` / `signature` / `model_name` | 有 | 无 | 规范化消息与 reasoning 回放 | `single_response()` |

### A1 `summarization.background`

```text
落地前（inference.rs，summarization_config()）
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

usage_responses（inference.rs:1234-1268）只用它算 prompt_tokens，
  extended_usage 帧里没有这个位 —— 因为仓库 proto 没声明
```

客户端压缩阈值用 `extendedUsage.contextInputTokens ?? inputTokens` 作「已用」，`maxTokens` 作分母（`121.js` `resolveExtendedUsage`）。有缓存命中时 `input_tokens` 会低估上下文占用，压缩比上游晚触发。这是**proto 落后 + 编码器丢字段**两件事：

1. `protocols/cursor/run_inference.proto:194-201` 补 `optional int32 context_input_tokens = 7;`（`aiserver_v1.proto:25955-25963` 已有，可作为对照）；
2. `usage_responses` 写入 `usage.context_input_tokens`。

### A5 `response_info` 与 thinking 语义

`ModelEvent` 里已有 `ThinkingSignature` / `RedactedThinking` / `Usage`，`single_response()`（`inference.rs:1104-1180`）把它们映射成 thinking 帧，但：

- `InferenceThinkingStreamPart.is_already_summarized` 未设 ⇒ 客户端把本地 reasoning 当「原始思维链」，upstream 当「已摘要推理」；客户端回放时只在「已摘要且有签名」时才替换成 `redacted-reasoning`。本地的 `project.rs:239-262` 目前无条件把带签名的 reasoning 重建为 Anthropic `thinking` block 回灌 provider，与客户端「已摘要」语义不一致；只有写对这位，两边对同一段 reasoning 的分类才相同。
- `InferenceResponseInfo` 从未发送 ⇒ 客户端落 `resolveResponse({id:"",modelId:"",timestamp,new Date,messages:[]})`，用流缓冲合成 assistant 消息，丢掉 reasoning 签名与 `model_provider_message_id`。两轮以上的会话，本地历史因此在 replay 上弱于上游。

这一条不改 `run_ready`，只改输出编码；语义与字段定义见 `docs/protocol/aiserver-v1.md`「`InferenceStreamResponse`」，落点是 `single_response()` 与 `usage_responses()` 旁的结束路径。

## B. 先做能力，再开广告

### B1 `request_compression` (19)

upstream：`[ZSTD, GZIP]`、`max_decoded_bytes=16MiB`、`treatment_percent=100`；一次 `invoke_model` 从 81,682 → 34,052 bytes。

本地现在**显式拒绝**压缩请求：

```text
inference.rs:677
  if invoke.delta_base.is_some() || invoke.compressed_request.is_some() {
      invocation_error(.., "RunInference delta or compressed requests are not supported")
```

所以顺序只能是「先实现 zstd/gzip 解码 → 再广告」，广告在先会让每一次被抽中 treatment 的调用直接失败。客户端分臂逻辑是 `sha256("run_inference_request_compression:" + requestId) % 100 < treatment_percent`，100% 时全部走压缩体。

### B2 `accepts_client_first_call_timings` (16 / 23)

upstream true/true。客户端只把它当埋点上报入口（`121.js` `clientFirstCallTimings`），两端 handler 都不读时序，开 23 还会每 5s 多带一条 26 字段的心跳帧。除非做 parity 对比，否则保持关闭（`docs/diff.md` §5 已记为「有意关闭」）。

### B3 `accepts_agent_events` (8)

upstream true。本地不开时客户端只多记一条 warn 并丢弃全部 `agent_event`，模型输出不变；唯一副作用是 `caller_records_classifier_call` 保持 false，与本仓库不接管 `ClassifyAgentAutoReview` 自洽。可开以消 warn，无功能收益（详见 `docs/protocol/aiserver-v1.md`「field 8」）。

## C. 不对齐（upstream 有值）

| 字段 | upstream | 不对齐的原因 |
|---|---|---|
| `summarization.model` | `gemini-3.7-flash-low` | 本地没有独立总结模型；`is_fallback_to_main_model` 的三处派生已覆盖 |
| `summarization.max_prompt_chars` | 2,800,000 显式 | 本地按窗口缩放，同一公式在 356k/256k 更收敛；官方是显式覆盖，不是必须照抄 |
| `prompt_model_metadata.vendor` / `prompt_version` / `self_identity_name` / `persona` | `cursor` / `cursor-0226` / `Auto` / `auto` | 一改就切到 Cursor 的 DSV3/Composer prompt、PascalCase MCP 工具名与 Matterhorn 规则（`docs/protocol/cursor-prompt-model-metadata.md` §9/§10）。本地按模型家族折叠，见 `LOCAL_LOOP.md` §36/§37 |
| `feature_flags`（178 个） | 满配 | 其中 `dynamicToolProfile:"final"` 会把静态 MCP 工具换成 `<dynamic_tools>` + `CallDynamicTool`；`userMessageTimestamps` 会往每条 user 消息插时间戳——属产品形态决定，需逐项实验。**这 178 个里只对齐 5 个形态中性键**（见 §A，`prompt_feature_flags()`）；其余分级与证据见 `docs/protocol/cursor-feature-flags.md`、`docs/diff.md` §6 |
| `estimated_cache_ttl_ms` | 3,600,000 | 只在 `disableBackgroundTaskFollowUp === false` 时被读；还必须与 `plugins/adapters/` 实际发的 `cache_control` 一致（当前 Anthropic 只发 `ephemeral`），填 1h 会说谎 |
| `self_summary_flavor` / `_include_transcript` | `xai-compact` / true | `xai-compact` 是 Grok 专属压缩 prompt（带 carrier segment 落盘）；`include_transcript` 还会读磁盘 transcript。插件模型走默认 `generic` |
| `metric_labels` (12) | 13 项 | 只并进客户端自己的 metrics（`121.js` `fe.ct(f,{...metricLabels, transport_mode})`），不进 prompt、不改行为 |
| `config_fingerprint` (17) | 32B | 只服务 speculative / delta 的配置比对；本地不做 delta，客户端只在 speculatively 回显时用 |
| `thinking_notes` (20) | `gemini-3.5-flash-lite` | `purpose=THINKING_NOTE` 是一条独立 invocation；本地 `start_invocation` 不区分 purpose，开了只会多一条无人消费的调用 |
| `accepts_delta_invocations` (18) | true | 需要 `delta_base` / seed / `prompt_cache_key` 整条链；与压缩请求一起在 `inference.rs:677` 被拒 |
| `accepts_tool_call_events` (15) | true | 已定稿保持 false：本地 handler 不读批次，开了只撑大帧体（`docs/protocol/aiserver-v1.md`「field 15」） |
| `resolved_model.built_in_model` | true | 全 bundle 只出现构造与逐字段拷贝，无语义读取点 |
| `prompt_cache_refill` (25) | 缺 | upstream 也没广告，不是差距 |

## D. 上游没给值、本地也缺的一组

`reasoning_effort` (30) / `effort_level` (39) / `progress_reminder_threshold` (38) / `post_tool_reminders` (51) / `long_reasoning_reminder` (53) / `supports_assistant_message_prefill` (40) 只被 `docs/diff.md` §5 与 `loop_nudge` 列在一起，但 `docs/up_sample.json` 里没有对应值。其中 `effort_level` 会装一层 middleware 改写每轮请求（`7764.js` `effort-level-middleware`），`long_reasoning_reminder` 需要 `arm` / `threshold_tokens` / `reminder_text` 三件套。

这组不是 parity 项，是「本仓库要不要引入该产品行为」。要动必须先确定文案与阈值，再单独成文。

## 落地顺序

```text
① summarization_config()          :866-880    仅 4 个布尔/阈值字段 + 1 个测试    ✓ 已落地
② feature flag（1 个）+ prompt_model_metadata() :832-863                          ✓ 已落地
                                              非空 feature_flags（5 键）+ line numbers ×2 + loop_nudge
③ proto field 7 + usage_responses :194-201 / :1234-1268                          待补
④ single_response() 的 thinking 语义 + response_info   （改输出编码，不碰握手）   待补
⑤ request_compression：解码器 → 放行 :677 → 广告 field 19                          待补
```

①② 互不依赖，都只动 `run_ready`；③ 需要先改 proto（`build.rs` 从 `protocols/cursor/run_inference.proto` 编译，`aiserver_v1.proto` 不整包编译，所以改的是 run_inference 那份）。④ 影响历史回放，改动面最大，放在最后。⑤ 依赖外部压缩库与新的请求解析分支。

每步完成后同步更新 `docs/diff.md` §1 与 §5 的对应行，并把 `local_sample.json` 里被对齐的差异标为已对齐。

## 验证

```sh
cd apps/desktop
nsh check && nsh test
cargo test -p nsh-app-cursor-byok-next --lib summarization
cargo test -p nsh-app-cursor-byok-next --lib prompt_model_metadata
cargo test -p nsh-app-cursor-byok-next --lib usage

# 抓包对照：同一轮 hello 的 run_ready 帧
# ~/.cursor-byok-next/cursor-proxy-debugger.db，比较 summarization.background /
# prompt_model_metadata.enable_line_numbers / extended_usage.context_input_tokens
```

现有断言可用于锁定不回退：`summarization_uses_the_resolved_model_identity`（`inference.rs:1717`）、`prompt_model_metadata_never_claims_a_composer_family`（`:1736`）、`agent_mode_configs_match_the_official_handshake`（`handshake.rs:38`）。

## 未确认

- `enable_line_numbers` 对 `<user_rules>` / skill catalog 之类非文件段落是否也有影响，只验证了 Read 结果与 `<code_selection>` / `<attached_files>` 的渲染路径。
- `loop_nudge` 注入的提醒文本与重复判定窗口（是否跨 tool result 计数）未逐行确认，只知道 middleware 只在 `minRepetitions` 命中时追加一条消息。
- `response_info` 与流缓冲的取舍顺序以 `docs/diff.md` §3 的抓包结论为准；`121.js` 中最终消息选择点未定位到具体函数。