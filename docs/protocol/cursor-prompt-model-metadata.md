# Cursor `RunInferencePromptModelMetadata` 与 `is_opus55`

## 结论

`RunInferencePromptModelMetadata` 是一整排「server → client 的模型身份位」。每个位的作用都是**在客户端本地拼装 prompt / 工具广告时切换一个分支**，都不是 provider 请求参数，不会发往 Anthropic/OpenAI。本文按位分节：§1–§7 是 `is_opus55`(field 50)，§8 是 `agent_mode_configs`(field 46/47)，§9 是 `is_composer_matterhorn`(field 27) 与整组 Composer 家族位，§10 是 `vendor`(field 1)。

`is_opus55` 唯一作用是在客户端 system prompt 中**条件插入 3 段 Opus 5.5 专用指令**：

```text
server 声明模型身份 ──► client 决定 prompt 形态 ──► provider 收到的 system prefix
      (field 50)              (本地拼接)                (被这三段改变)
```

BYOK 当前把该字段留在 `..Default::default()`(`false`)，因此这 3 段不会出现；同时它们位于 system prompt 前缀中部，开关必须由**稳定的模型配置**推导，不能按请求/回合变化，否则 prefix cache 失效。

---

## 1. 字段位置

```text
protocols/cursor/run_inference.proto                    # 938 行；run_inference wire schema 全集
└── message RunInferencePromptModelMetadata              # 681–743 行；模型身份标志集合
    ├── string vendor = 1                                # "anthropic" / "openai"；见 §10
    ├── string prompt_version = 2                        # "latest" / "gpt5-codex" / "dsv3-*"
    ├── bool is_opus45/46/48 = 17/18/19                  # 各代 Opus 专属 prompt 分支
    ├── bool is_opus5 = 20                               # Opus 5 家族（子串匹配，含 5.5）
    ├── bool is_opus55 = 50                              # ← 本节主题；Opus 5.5 独立位
    ├── bool is_fable5/51 = 21/43
    ├── bool is_gpt5*/is_codex_family = ...              # GPT 家族位
    └── bool is_claude_4x = 16, is_sonnet4 = 10, ...
```

field 号乱序（50 排在 21 之后）是因为**增量插入**：旧客户端按 protobuf 默认值 `false` 忽略未知 field，新客户端读新位。

携带位置：

```text
RunInferenceRunReady                                   # 778–805 行
└── prompt_model_metadata = 4                          # 783 行；每个 run 只生成一次
```

服务端生成点（BYOK 本地 loop）：

```text
server/src/cursor/inference/service.rs                   # 1175 行；单次 RunInference 流的所有者
├── run_ready()                     # 425–468 行；构造 RunInferenceRunReady
│   └── prompt_model_metadata       # 445–462 行；只设置 5 个位 + 结构字段
└── serve()                         # 294 行；run_request → run_ready 只发一次
```

---

## 2. 客户端消费链路

以 Cursor **3.30.14** 安装包为证据（`/Applications/Cursor.app/Contents/Resources/app`）：

```text
RunInferenceRunReady.prompt_model_metadata
        │
        ▼  agent-host: module 26814
   f(metadata, modelId) ──► { promptModelInfo: b(metadata, modelId), ... }
        │                        │
        │                        └── b() 逐字段拷贝；无名字兜底、无 OR 合并
        ▼
   ae(): const A = E.promptModelInfo
         if (A === undefined) throw F("unrecognized-model-family", modelId)
        │
        ▼
   prompt 渲染器
   ├── computer_use 段:     !0===e.modelInfo.isOpus55 && <p>…</p>
   └── 沟通段:              !0===e.modelInfo.isOpus55 && <p>…</p>
```

关键事实：

| 事实 | 位置 | 含义 |
| --- | --- | --- |
| `b()` 是纯赋值 | `extensions/cursor-agent-host/dist/3891.js` | `isOpus55: e.isOpus55`，**不会**从 model 名反推 |
| 准入白名单 | 同上，`b()` 开头 | `vendor ∈ {anthropic,openai,google,xai,zai,cursor,unknown}` 且 `prompt_version ∈ {dsv3-1018,dsv3-1205,cursor-0226,latest,gpt5-codex,codex-cloud,haiku}`，否则返回 `undefined` |
| 失败是抛错 | 同上，`ae()` | `metadata-unavailable` / `unrecognized-model-family`，不是“静默无补丁” |
| 名字启发式另有用途 | `cursor-agent-exec` / `cursor-local-agent-runtime` 的 `bLe()` | 仅服务 Task 子代理配置、埋点标签等，**不参与**主 prompt 的这三段 |
| 经典 workbench 不消费 | `out/vs/workbench/workbench.desktop.main.js` | 只有 protobuf field 描述符，无 `.isOpus55` 读取点 |

结论：**在本地 loop 路径上，`is_opus55` 是这三段 prompt 的唯一开关，没有第三态。**

---

## 3. 三段 prompt 的原文与用途

### 3.1 `computer_use` 段（挂载条件：computer-use 能力开启）

```text
section: computer_use > Tool Usage
base:    "The `computer` tool accepts a list of actions to execute sequentially.
          Each action will be performed in order, and a screenshot will be captured
          after all actions complete."
+ isOpus55:
         "Here `computer` is a plain custom tool with the schema in its definition,
          not the provider computer toolset: there are no per-action member tools,
          no `toolset_name`, and each call returns its own screenshot. Follow the
          schema exactly, and read the returned screenshot before deciding the next
          action instead of assuming a batch landed."
```

**纠正的偏差**：Opus 5.5 倾向把 `computer` 当成 Anthropic 原生 computer-use toolset（原生是 “toolset + 每个 action 一个成员工具”）。这里强制说明：只有 1 个普通自定义工具、action 是列表参数、截图逐次返回、**必须读截图再决定下一步**。

### 3.2 进度汇报段（挂载条件：`!isFable5 && isOpus5` 且 `isOpus55`）

```text
section: communicating_with_the_user
+ isOpus55:
         "A progress note only helps if the user can see it. Keep each one to a
          sentence or two of plain text: a longer aside tends to become reasoning
          the user never sees, and from their side the turn looks silent. Say what
          you did, what you found, or what you need next, not a restatement of the
          plan. When a check fails or a step is blocked, put that in the note
          instead of routing around it quietly."
```

**纠正的偏差**：Opus 5.5 倾向把过长旁白写进 thinking/reasoning，而客户端默认不展示 thinking → 用户侧看到长时间静默。要求：1–2 句可见纯文本，说明“做了什么 / 发现了什么 / 下一步要什么”，失败与阻塞必须显式写出。

### 3.3 原文转发段（挂载条件：`!isFable5 && isOpus5 && isOpus55` 且 `SEND_TO_USER` 存在、`SEND_MESSAGE` 不存在）

```text
+ isOpus55 && SEND_TO_USER:
         "When the user must see something exactly as written before the turn ends,
          such as a partial result, a command for them to run, or a question you are
          not blocking on, call `SEND_TO_USER` with that content instead of folding
          it into surrounding text; it reaches the user verbatim."
```

**纠正的偏差**：防止把“必须逐字看到”的内容（部分结果、要用户执行的命令、不阻塞的提问）混进正文——正文可能被折叠/摘要/被 reasoning 吸收。强制走发送工具。

### 3.4 触发条件矩阵（易错点）

```text
                      is_opus55
                     false   true
                   ┌───────┬──────────────────────────────────────┐
isOpus5 && !isFable5│  无   │ 沟通段 #2、#3                        │
                   ├───────┼──────────────────────────────────────┤
否则                │  无   │ computer_use 段 #1（若有 computer）  │
                   └───────┴──────────────────────────────────────┘
```

即：**#2/#3 实际要求 `is_opus5 = true` 与 `is_opus55 = true` 同时成立**（mount gate 是 `!isFable5 && isOpus5`），`is_opus55` 只是段内条件。只开 `is_opus55` 不开 `is_opus5` 不会得到沟通段。

---

## 4. 为什么单独开 `is_opus55` 而不复用 `is_opus5`

```text
client 名字启发式（bLe）,仅用于非 prompt 场景
  isOpus5  = id.includes("opus-5")   || includes("opus 5")     ← "opus-5-5" 也命中
  isOpus55 = includes("opus-5-5") || includes("opus-5.5") || includes("opus 5.5")
```

- `is_opus5` 是子串匹配，`opus-5-5` 天然落在里面，无法区分 5 与 5.5。
- Cursor 的 prompt 按版本调优：已对 base 5 调好的文本不动，5.5 的新偏差用新增位单独打补丁。
- 分工上：`is_opus5`/`is_opus48`/`is_fable5`/`is_fruitcake` 还参与 `reasoningEffort` 后缀解析（`-xhigh`/`-max`/`-high`…）；`is_opus55` 在本地 loop 中**只影响 prompt 拼装**。

---

## 5. BYOK 现状

```text
server/src/cursor/inference/service.rs:445
    prompt_model_metadata: Some(pb::RunInferencePromptModelMetadata {
        vendor: if anthropic { "anthropic" } else { "openai" }.into(),   # 白名单内, OK
        prompt_version: "latest".into(),                                  # 白名单内, OK
        is_claude_4x: claude,                                             # display_name 含 "claude"
        is_sonnet4: claude && name.contains("sonnet"),
        is_gpt5_family: gpt5,                                             # name.starts_with("gpt-5")
        is_gpt5: gpt5,
        persona: "auto".into(),
        self_identity_name: "Cursor".into(),
        agent_token_limit: ...,
        agent_mode_configs: agent_mode_configs(),
        ask_question_config: ...,
        subagent_model_config: ...,
        ..Default::default()          # ← is_opus5 / is_opus55 / is_sonnet45 / is_fable* 全为 false
    }),
```

推论：

| 配置的模型 | 客户端行为 | 与官方差异 |
| --- | --- | --- |
| Claude Opus 5.5 | `is_opus5 = false`, `is_opus55 = false` | 三段全无：可能把 `computer` 当原生 toolset、长旁白落进 reasoning、逐字内容被折叠 |
| Claude Sonnet | `is_claude_4x = true`, `is_sonnet4 = true` | 只命中这两位的分支，`is_sonnet45 = false` |
| GPT-5.x | `is_gpt5 = true`、`is_gpt5_family = true` | `is_gpt51/52/54/55/56`、`is_codex_family` 全 false，GPT 细分分支不出现 |

即：当前 BYOK 只声明“粗粒度家族”，所有**代际细分位**均为 false。`vendor` 的完整消费路径见 §10。

---

## 6. 若要让 BYOK 命中这些分支

改动只集中在一个纯函数（当前 `run_ready` 每次 run 只执行一次，天然满足“稳定输入”）：

```text
server/src/cursor/inference/service.rs
└── run_ready()  # 425–468 行
    派生规则（按顺序判定，先具体后笼统）：
      name      = display_name.to_ascii_lowercase()
      anthropic = model_type == ModelType::Anthropic
      is_opus55 = anthropic && (name.contains("opus-5.5") || name.contains("opus-5-5") || name.contains("opus 5.5"))
      is_opus5  = anthropic && (is_opus55 || name.contains("opus-5") || name.contains("opus 5"))
      ...
```

前置条件与约束：

| 项 | 要求 |
| --- | --- |
| `vendor` | 必须留在白名单（`anthropic`/`openai`），否则客户端抛 `unrecognized-model-family` |
| `prompt_version` | 必须留在白名单（当前 `latest` 合法） |
| 稳定性 | 只能依赖 `ModelConfig`（display_name/model_type），不能依赖请求内容、回合数、工具开关 —— 这三段在 system prefix 中部，翻转即 cache 失效 |
| 一致位 | 只设 `is_opus55` 而不设 `is_opus5`，沟通段仍然不出现（见 3.4） |
| 测试 | `server/src/api/cursor/handlers/run_inference_tests.rs`（892 行）已有 `prompt_model_metadata` 断言范式，可加“Opus 5.5 名称 → 两个位都为 true”的用例 |

不建议做的：用 `feature_flags` 或按回合动态开关来控制这三段；也不建议让 provider 侧补写等价 prompt（那是另一条会破坏 provider 中立性的路径）。

---

## 7. 验证方法

```bash
# 1) 字段与生成点
rg -n "is_opus55" protocols/cursor/run_inference.proto
rg -n "prompt_model_metadata" server/src/cursor/inference/service.rs

# 2) 客户端是否有名字兜底（在本地 loop 路径上应只看到纯赋值）
rg -o '.{0,120}isOpus55:.{0,120}' /Applications/Cursor.app/Contents/Resources/app/extensions/cursor-agent-host/dist/3891.js

# 3) 三段 prompt 的实际挂载点
rg -o '.{0,200}isOpus55&&.{0,200}' /Applications/Cursor.app/Contents/Resources/app/extensions/cursor-agent-exec/dist/main.js

# 4) 运行现有测试
cargo test -p cursor-server run_ready
```

证据版本：Cursor `3.30.14`（`/Applications/Cursor.app/Contents/Resources/app/package.json`）。升级 Cursor 后上述 bundle 中的函数名与段名可能变化，结论的验证方式不变。

---

## 8. `agent_mode_configs` / `use_new_plan_mode_prompts`

### 8.1 字段

```text
protocols/cursor/run_inference.proto
├── RunInferencePromptModelMetadata
│   ├── repeated RunInferenceAgentModeConfig agent_mode_configs = 46
│   └── optional bool use_new_plan_mode_prompts = 47
├── RunInferenceAgentModeConfig                        # 495–499 行
│   ├── string mode_id = 1                             # agent / chat / plan / debug / triage / multitask
│   ├── bool enable_ask_question_tool = 2              # 该 turn 是否广告 AskQuestion
│   └── optional RunInferenceSwitchModeToolConfig switch_mode_tool_config = 3
└── RunInferenceSwitchModeToolConfig { repeated string target_modes = 1 }
```

### 8.2 客户端消费链路（Cursor 3.32.10，`agent-host-daemon/dist/bin/daemon.cjs`）

```text
modeConfigFromWire(metadata)
├── agent_mode_configs 为空          → modeConfig = undefined（仅 Agent turn 用 PRE_MODE_CONFIG_AGENT_ONLY）
├── 逐行 unifiedModeIdToAgentMode    → agent/chat/plan/debug/triage/multitask；spec 与其他值被丢弃
└── use_new_plan_mode_prompts ?? false

modeConfigForTurn(modeConfig, turnMode, …)
└── 行缺失 → UnsupportedResolvedModelError("mode-config-unavailable") → 整个 turn 失败（仅 Agent 可退化）
```

每轮工具与 prompt 的取值：

| 消费者 | 取值 |
|---|---|
| `shouldEnableManagedLocalAskQuestionTool` | 当轮 mode 行的 `enableAskQuestionTool`；`rowFor` 找不到行会抛错 |
| `isManagedLocalAskQuestionDisabled` | `!plan 行的 enableAskQuestionTool` → plan 的 `PlanModeSystemReminder.askQuestionsInline` |
| `resolveManagedLocalSwitchModeToolConfig` | 当轮行的 `targetModes` 先按 `LOCAL_LOOP_SWITCH_MODE_TARGET_IDS`（= agent/plan/chat/debug/multitask）过滤，再决定是否广告 `SwitchMode` 工具与 `mode_selection` 段 |
| `SwitchModeUsageInstructionsSection` | `targetModes` 含 `plan` / `debug` 才出现对应 bullet |
| `useNewPlanModePrompts` | plan turn 的 `featureFlags.useNewPlanModePrompts`，切换 plan prompt 版本 |

`ask_question_config`（field 48）与 `agent_mode_configs` 是两条独立来源：前者只给 `toolName` / `autoRejectFirst`；当轮是否**广告**工具只看行的 `enableAskQuestionTool`。

### 8.3 upstream 实抓（`docs/up_sample.json`，Cursor 3.32.10 / grok-4.5）

| mode_id | enable_ask_question_tool | switch target_modes |
|---|---|---|
| agent | 缺省 false | `["plan","agent"]` |
| chat | 缺省 false | — |
| plan | 缺省 false | `["plan","agent"]` |
| debug | 缺省 false | — |
| triage | 缺省 false | — |
| multitask | 缺省 false | — |

`use_new_plan_mode_prompts = false`。

### 8.4 本地 loop 的取值决定

`apps/desktop/src/loop_service/inference.rs` 的 `agent_mode_configs()` 照抄该表：

- 6 行齐全（缺行即 turn 失败）；
- 只有 `agent` 与 `plan` 带切换配置，目标固定 `["plan","agent"]`；`multitask` 由客户端在 root 会话里再过滤一次；
- `enable_ask_question_tool` 显式 `false`：wire 上等价于缺省，但显式写出来，避免读者以为漏填；
- `use_new_plan_mode_prompts = Some(false)`，与官方一致。

这不是“少广告一个工具”的取舍：`AskQuestion` 是否出现决定 plan turn 会不会走 inline 提问（`askQuestionsInline`），`SwitchMode` 目标决定模型能跳到哪些模式。三者必须按官方组合一起给，混搭会得到上游不存在的工具面。字段位于 prompt 前缀的 mode 段，取值只依赖常量，不随请求变化，prefix cache 不受影响。

### 8.5 验证

```bash
# wire 对照
rg -n '"agent_mode_configs"' docs/up_sample.json docs/local_sample.json

# 客户端消费点
D=/Applications/Cursor.app/Contents/Resources/app/extensions/cursor-agent-host/dist/agent-host-daemon/dist/bin/daemon.cjs
rg -o 'function modeConfigFromWire.{0,900}' $D
rg -o 'function resolveManagedLocalSwitchModeToolConfig.{0,400}' $D

# 本仓库
cargo test -p nsh-app-cursor-byok-next --lib agent_mode
```

---

## 9. `is_composer_matterhorn` 与 Composer 家族位

### 9.1 字段

```text
protocols/cursor/run_inference.proto
└── RunInferencePromptModelMetadata
    ├── bool is_composer1             = 24
    ├── bool is_composer15            = 25
    ├── bool is_composer2             = 26
    ├── bool is_composer_matterhorn   = 27   # ← 本节主题；Composer 家族最新一代
    ├── bool is_grok45_product_prompt = 28
    ├── bool is_raw_training_slug     = 29
    ├── bool is_grok46_product_prompt = 34
    ├── bool use_dsv3_harness         = 31
    ├── string persona                = 35
    └── map<string, RunInferenceFlagValue> feature_flags = 36
```

Matterhorn 是 Cursor 内部代号，客户端把它当“Composer 家族”的标签。家族成员由**模型 slug** 判定，不是由字段本身判定（`h2e` / `isComposerMatterhornProductSlug`）：

```text
composer-2.5 / composer-2-5 / composer-2.6 / composer-2-6 / *matterhorn* / vega / vega-fast
grok-4.5 / grok-4.6 / grok-4.6-fast
→ 家族 = "matterhorn"，prompt_version = "cursor-0226"
```

### 9.2 客户端消费链路（Cursor 3.32.10，`cursor-agent-host/dist/121.js` + `daemon.cjs`）

```text
RunInferenceRunReady.prompt_model_metadata
        │
        ▼  b(metadata, resolvedModelId)
   白名单：vendor ∈ {anthropic,openai,google,xai,zai,cursor,unknown}
           prompt_version ∈ {dsv3-1018,dsv3-1205,cursor-0226,latest,gpt5-codex,codex-cloud,haiku}
   逐字段纯赋值：isComposerMatterhorn: e.isComposerMatterhorn
        │  （不从 model 名反推；名字启发式只服务 Task 子代理与 dsv3 session options）
        ▼
   le(): promptModelInfo 为 undefined → UnsupportedResolvedModelError("unrecognized-model-family")
        │  “Local loop can't run this model”，不是静默降级
        ▼
   metadata.useDsv3Harness ? createManagedLocalDsv3AgentConfig(...) : createManagedLocalUnifiedAgentConfig(...)
```

`is_composer_matterhorn` 只在 **DSV3 配置分支**里有意义；`use_dsv3_harness=false` 时它基本是死字段。

| # | 客户端行为 | 命中条件 | 位置 |
|---|---|---|---|
| 1 | user_info prompt 换成 DSV3 变体（把 agent notes 行换成 `Note: Prefer using absolute paths…`） | `isDsv3() \|\| isComposerMatterhorn` | `fhe()` |
| 2 | 自定义 user rules 换成 `MATTERHORN_TRAINING_*` + skill/MCP 提醒 + Shell/Await 专用规则 | `isComposerMatterhorn && enableComposer2CustomUserRules`，`enableMatterhornPromptTweaks` 再细分 | `Uhe()` / `getComposer2CustomUserRulesForModel()` |
| 3 | 沟通风格默认 `simple`（只留 base 文本 + persona 行，不塞长通信块） | `communicationStyle ?? (isComposerMatterhorn ? "simple")` | `Dsv3Agent0226SharedPrefix` |
| 4 | MCP 文件系统工具名改 PascalCase（`CallMcpTool` / `ListMcpResources` / `FetchMcpResource`） | `isComposerMatterhorn && !isRawTrainingSlug` | `Rue()` / `_I()` |
| 5 | 启用“激进异步委派”multitask 指令 | `isComposer2 \|\| (isComposerMatterhorn && !isRawTrainingSlug)` | `usesAggressiveMultitaskInstructions()` |
| 6 | shell/wake 通知文案换 Composer 版 | `isComposer1/15/2/Matterhorn` | `isComposerModel()` |
| 7 | 行号策略：`enableLineNumbers=true, sparse=10` | `Lat() && promptVersion=="cursor-0226"` | `Mat()` |
| 8 | Ask 模式过滤编辑工具 | `Lat() && promptVersion=="dsv3-1018"` | `Bat()` |

### 9.3 配对位（只看 27 会误判）

```text
                       use_dsv3_harness = false        use_dsv3_harness = true
                    ┌──────────────────────────┬─────────────────────────────────────┐
is_composer_        │ 27 基本无效               │ prompt_version="cursor-0226"         │
matterhorn = false  │                          │  ├─ Composer-2 / 15 规则              │
                    ├──────────────────────────┼─────────────────────────────────────┤
is_composer_        │ 同上：没有 DSV3 配置，     │ Matterhorn 规则全套（DSV3 prompt、   │
matterhorn = true   │ 27 只影响少量 UI 判定      │ simple 沟通、PascalCase MCP、行号）    │
                    └──────────────────────────┴─────────────────────────────────────┘
```

| 配对位 | 作用 |
|---|---|
| `prompt_version` | 选 prompt 家族；`cursor-0226` 才进 `Dsv3Agent0226SharedPrefix`，27 的规则只在这里生效 |
| `use_dsv3_harness` | 选 `createManagedLocalDsv3AgentConfig` 还是 `Unified`；决定 persona 是否必需 |
| `is_raw_training_slug` | 与 27 组合 = 训练/eval 原始 checkpoint：关 MCP instructions、关 recent_agents、关 git user rules、关 AskQuestion 过滤，只留 UI 验证规则 |
| `persona` | dsv3 分支必需，必须在 `{anonymous,composer,auto,grok,grok-4.5,grok-4.6,grok-4.7}`；缺失 → `dsv3-persona-unavailable` |
| `is_grok45/46_product_prompt` | 叠加 thinking 默认值、Grok 46 通信 V2、AskQuestion 多选等 |

`27 + 29` 永远不是“顺手都填 true”：那是训练态，会主动裁掉 MCP 说明与 recent agents。

### 9.4 upstream 实抓（`docs/up_sample.json`，Cursor 3.32.10 / `cursor-grok-4.5-high`）

| 字段 | 抓包值 | 内置 pinned `grok-4.5` preset | 说明 |
|---|---|---|---|
| `vendor` / `prompt_version` | `cursor` / `cursor-0226` | 同 | Composer 家族固定 |
| `is_composer_matterhorn` | `true` | `true` | 典型 Matterhorn run |
| `is_grok45_product_prompt` | `true` | `true` | 与 27 联动 |
| `use_dsv3_harness` | `true` | `true` | 客户端才走 DSV3 配置 |
| `persona` / `self_identity_name` | `auto` / `Auto` | `grok-4.5` / `Grok 4.5` | **Auto picker 路由到 grok-4.5**：家族位按 resolved model 填，自称按用户选的 Auto |

对照 `docs/local_sample.json`（本地 Magpie）：`vendor=openai`、`prompt_version=latest`、27/28/31 全缺、`feature_flags` 为空。这正是 `docs/diff.md` §1 记录的握手差异来源。

### 9.5 本地 loop 的取值决定

`apps/desktop/src/loop_service/inference.rs` 的 `prompt_model_metadata()`：

- **27 及整组 Composer 家族位恒为 false**（`..Default::default()` + 注释指向本节）；
- `vendor` 仍按 provider 落 `anthropic` / `openai`（白名单内），`prompt_version` 仍为 `latest`（白名单内），保证不会触发 `unrecognized-model-family`；
- `persona="auto"`、`self_identity_name="Cursor"` 保持，不因模型名变化；
- 测试 `prompt_model_metadata_never_claims_a_composer_family` 用 `Composer 2.5 Fast / composer-2-6 / Vega / Grok 4.6 / Matterhorn` 五个显示名锁死：27/28/34/29/31 全 false、`feature_flags` 为空、`resolved_model` 仍在。

为什么不开：插件模型名可以是任意字符串，slug 命中只说明**名字像**，不说明客户端的 Composer prompt、工具名、MCP 形态适配这个模型。开 27 会同时切掉 4 件事：本 loop 的 prompt、沟通风格、MCP 工具名大小写、user rules 套。它们都在 system prefix 里，一旦按名字或回合抖动就会破 prefix cache。

真要接 Composer 形态，必须整组一起开且由**稳定模型配置**派生：`vendor=cursor`、`prompt_version=cursor-0226`、`use_dsv3_harness=true`、`persona` 在白名单、`is_raw_training_slug=false`，同时把 prompt 与工具名改成 DSV3 版本。

### 9.6 验证

```bash
# wire 字段
rg -n "is_composer_matterhorn|use_dsv3_harness|is_raw_training_slug" protocols/cursor/run_inference.proto

# 客户端读取点（纯赋值 + 白名单）
A=/Applications/Cursor.app/Contents/Resources/app/extensions/cursor-agent-host/dist/121.js
rg -o '.{0,120}isComposerMatterhorn:.{0,120}' "$A"
rg -o 'KNOWN_VENDORS=\[[^]]*\]' \
   /Applications/Cursor.app/Contents/Resources/app/extensions/cursor-agent-host/dist/agent-host-daemon/dist/bin/daemon.cjs

# 家族 slug 判定与 prompt 分支
rg -o 'function h2e\(e\).{0,260}' /Applications/Cursor.app/Contents/Resources/app/extensions/cursor-local-agent-runtime/dist/main.js
rg -o 'function getComposer2CustomUserRulesForModel.{0,900}' \
   /Applications/Cursor.app/Contents/Resources/app/extensions/cursor-agent-host/dist/agent-host-daemon/dist/bin/daemon.cjs

# 本仓库
cargo test -p nsh-app-cursor-byok-next --lib prompt_model_metadata_never_claims_a_composer_family
```

---

## 10. `vendor`

### 10.1 字段

```text
protocols/cursor/run_inference.proto
└── RunInferencePromptModelMetadata
    └── string vendor = 1     # 服务端→客户端：模型家族标签
```

`vendor` 是 **server → client 的模型家族标签**，唯一作用是让客户端在本地拼 prompt / 选工具集时走哪个分支。它**不是 provider 提示**：既不会随请求发往 Anthropic/OpenAI/xAI，也不决定上游 API 形态（那是 `plugins/adapters/` 按插件 `protocol` 决定的）。

携带位置与其他身份位相同：`RunInferenceRunReady.prompt_model_metadata = 4`，每个 run 由 `RunRequest` 生成一次。

### 10.2 客户端消费链路（Cursor 3.32.10）

白名单准入（两份 bundle 同一逻辑）：

```text
cursor-agent-host/dist/121.js  module 26814   b(metadata, resolvedModelId)
cursor-agent-host/dist/agent-host-daemon/dist/bin/daemon.cjs:26628  promptModelInfoFromWire
cursor-agent-host/dist/agent-host-daemon/dist/bin/daemon.cjs:26630  KNOWN_VENDORS / KNOWN_PROMPT_VERSIONS

KNOWN_VENDORS = ["anthropic","openai","google","xai","zai","cursor","unknown"]
vendor = metadata.vendor === "gemini" ? "google" : KNOWN_VENDORS.find(== metadata.vendor)
vendor === undefined 或 prompt_version 不在白名单 → promptModelInfo = undefined
```

随后 `daemon.cjs:26659`：

```text
const modelInfo = metadata.promptModelInfo;
if (modelInfo === void 0) throw UnsupportedResolvedModelError("unrecognized-model-family", resolvedModelId)
```

错误文案（`daemon.cjs:26605`）：“This build does not recognize the model family of <model>. Update Cursor or disable agent_host_local_loop.” —— **整轮失败，不是静默降级**。`prompt_model_metadata` 整个缺失则更早失败（`metadata-unavailable`）。

| 发给客户端的值 | 结果 |
|---|---|
| `anthropic` / `openai` / `google` / `xai` / `zai` / `cursor` / `unknown` | 通过 |
| `gemini` | 通过，被当 `google` 的别名 |
| 空串、`magpie`、插件 id、其它任意字符串 | 整轮失败 |
| 字段整体缺失 | 更早失败（`metadata-unavailable`） |

通过白名单后，`vendor` 的消费点（行号随版本失效，检索方式见 10.5）：

| 消费者 | 条件 | 效果 | 证据 |
|---|---|---|---|
| `defaultAgentToolsGenerator` 工具集分支 | `anthropic` / `google` / `xai` / `zai` / `unknown` | `StrReplace` + `Write` | daemon.cjs:25091 |
| 同上 | `openai` 且 `isGpt5Family` | `ApplyPatch`（补丁改文件） | 同上 |
| 同上 | `openai` 且非 gpt5 | `StrReplace` + `Write` | 同上 |
| 同上 | `cursor` | 与 openai 同构；`cursor` + dsv3 `prompt_version`（`dsv3-1018`/`dsv3-1205`/`cursor-0226`）要求走 `dsv31018ToolsGenerator`，否则抛错 | daemon.cjs:25091、25092 |
| Computer Use | `anthropic` | 才启用 `computer` 工具与 V2 桌面通道 | daemon.cjs:19133、25099 |
| Semantic Search 工具参数 | `anthropic` | 注入 `{enabled, required, topK}`；其它 vendor 不注入 | daemon.cjs:25109 |
| MCP 工具 tuple schema 转换 | `anthropic`，或模型 id 以 `claude-` / `anthropic/claude-` 开头 | 才转换 | daemon.cjs:19397 |
| 工具参数解析失败提示 | `zai`（`GLM_TOOL_CALL_TEMPLATE_VENDOR`） | 追加「`<arg_key>` / `<arg_value>` 标签要写成 JSON」提示 | daemon.cjs:17994、18003 |
| 埋点 `modelLabels` / `promptPrefixObservation` | 任意 | 只做标签：`gemini`→`google`，空值→`unknown` | daemon.cjs:21780、26626 |

`vendor` 影响的是**工具定义集合与工具行为**（进而改变 tool 段 prompt），不改变通用 system prompt 正文的组织方式——后者由 `prompt_version` + `feature_flags` + 各 `is_*` 身份位控制（见 §1–§9）。

### 10.3 upstream 实抓

| 抓包 | `vendor` | 模型 | 客户端工具集 |
|---|---|---|---|
| `docs/up_sample.json:40` | `cursor` | `cursor-grok-4.5-high` | `cursor` 分支；`isGpt5Family=false` → `StrReplace`+`Write` |
| `docs/local_sample.json:32` | `openai` | `plugin:…/dumate/deepseek-v41-flash` | `openai` 分支；非 gpt5 → `StrReplace`+`Write` |

官方对 Cursor 自有模型（Composer、Grok）发 `cursor`，`prompt_version` 为 `cursor-0226`；本地 Magpie 发 `openai`/`anthropic`，`prompt_version` 为 `latest`。两者都在白名单内，所以握手通过。

### 10.4 本地 loop 的取值决定

```text
apps/desktop/src/loop_service/inference.rs
├── :281   LocalModel.vendor = model.provider_type      # 插件模型的 provider_type
└── :820   prompt_model_metadata()
     anthropic = vendor ∈ {"anthropic","messages"}（大小写不敏感） || display_name 含 "claude"
     vendor    = anthropic ? "anthropic" : "openai"
```

- **必须折叠成白名单值**：Magpie 内置 provider 的 `providerType` 是 `magpie`（`crates/builtin-magpie/magpie/provider.ts:110`），其它插件是 `plugin` 或任意串，直接透传会让整轮 local loop 以 `unrecognized-model-family` 失败。折叠成 `anthropic`/`openai` 只声明“工具集形态”，不改变上游协议——真正的报文形态由 `plugins/adapters/mod.rs` 的 `ProtocolKind::parse`（`openai-chat` / `openai-responses` / `anthropic`）决定。
- **只依赖稳定模型配置**：`vendor` 经工具集分支改变工具定义，位于 prompt 前缀中；取值只能来自 `display_name` + `provider_type`，不能按回合或请求内容翻转，否则 prefix cache 失效。
- **客户端比对是精确匹配**：`KNOWN_VENDORS.find(known === metadata.vendor)`，不做大小写折叠；本仓库只发小写字面量（`"anthropic"` / `"openai"`），从不回显插件的原始大小写。
- **已知取舍**：Gemini / Grok / GLM 等模型目前被压成 `openai`（显示名含 `claude` 时压成 `anthropic`），`google` / `xai` / `zai` 三个分支永不命中。最直接的可见后果：GLM 的 `<arg_key>` 畸形参数不再收到专属提示，工具集按 openai 处理。若要让这些分支命中，需从插件 `protocol` + 模型家族推导更细的 vendor，并先把工具面变化记进 `apps/desktop/docs/LOCAL_LOOP.md` 的差异表。
- **不要发的值**：`magpie`、`plugin`、空串、插件 id。它们唯一的结果是整轮失败。

### 10.5 验证

```bash
D=/Applications/Cursor.app/Contents/Resources/app/extensions/cursor-agent-host/dist/agent-host-daemon/dist/bin/daemon.cjs
A=/Applications/Cursor.app/Contents/Resources/app/extensions/cursor-agent-host/dist/121.js

# 白名单与别名
rg -o 'KNOWN_VENDORS=\[[^]]*\]' "$D"
rg -o '.{0,150}function promptModelInfoFromWire.{0,400}' "$D"

# 硬失败点
rg -o 'unrecognized-model-family' "$D"

# 各消费点
rg -o 'switch\(props\.modelInfo\.vendor\).{0,700}' "$D"
rg -o 'modelInfo\?\.vendor!=="anthropic"' "$D"
rg -o 'modelVendor===GLM_TOOL_CALL_TEMPLATE_VENDOR' "$D"

# wire 对照
rg -n '"vendor"' docs/up_sample.json docs/local_sample.json

# 本仓库
cargo test -p nsh-app-cursor-byok-next --lib prompt_model_metadata
```

`prompt_model_metadata_folds_plugin_vendors_into_known_labels` 锁定折叠规则：`magpie` / `plugin` / 空串 → `openai`，`anthropic` / `ANTHROPIC` / `messages` → `anthropic`，显示名含 `claude` 时即使 `provider_type` 是 `magpie` 也落 `anthropic`；所有用例的 `prompt_version` 都是 `latest`。