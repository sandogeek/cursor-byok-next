# 未落地：先选定方案 A 或 B

本文件是候选设计，**不要实现**。

删掉 CatalogCache 的 15s TTL 不是独立可做的一步：

- **方案 A**（现状）：JS `models.list` + TTL。HTTP 网关目录靠过期自动重拉。删 TTL 会让 picker 停在第一次缓存。
- **方案 B**：Rust 直连推理 + catalog（见 [PLUGIN_DIRECT_STREAM.md](PLUGIN_DIRECT_STREAM.md)）。那时才需要推送/强制/周期刷新，而不是「TTL 改成永久命中」本身。

方案 A 与 B 选定前不要落地 `models.changed` 推送，也不要删 TTL。

---

# 插件模型数据去插件化：推送驱动缓存

## 目标

每次 `RunInference` 路由时不再经过插件 VM 拉取模型列表。插件主动通知 host 模型数据已变化，host 在后台重拉并更新 `CatalogCache`；`configured_models()` 变成纯内存读。

## 现状路径

```
RunInference(BidiAppend)
  → InferenceService::begin()
    → load_models()
      → PluginHost::configured_models()
        → 对每个 provider 调 provider_models(..., CatalogRefresh::Cached, ...)
          → CatalogCache::get() 命中（15 s TTL）→ 返回
          → TTL 过期 / 首次 → worker.invoke("models.list") → 插件 VM  ← 瓶颈
```

每次请求如果 TTL 过期就会同步穿透到插件 VM。`configured_models()` 在 `backend/catalog.rs` 有 5 处调用（`available_models` / `usable_models` / `default_model` / `default_model_for_cli` / `default_model_nudge`），加上 `inference/mod.rs` 的 2 处，共 7 处全部受影响。

## 目标路径

```
PluginHost::managed()
  → tokio::spawn(warm_up_catalogs)    ← 新增：一次性预填 CatalogCache
  → tokio::spawn(run_refresh_debouncer)

插件 VM（任意时刻）
  → host.models.changed({ providerId, resourceIds? })
    → HostContext::call("models.changed", ...)   ← host_calls.rs 新 arm
      → models_notifier 闭包                     ← HostContext 新字段
        → 写入 HostInner::refresh_pending + notify_one
        → run_refresh_debouncer 防抖 1.5s 后
          → provider_models(..., CatalogRefresh::Forced, ...)
          → CatalogCache::store(...)

RunInference(BidiAppend)
  → InferenceService::begin()
    → load_models()
      → PluginHost::configured_models()
        → CatalogCache::get()   ← 纯内存，不走 VM
```

## 不变量

- `sync_provider_models_for_resource`（resource 变更时强制刷新）保持不变，推送是对它的补充。
- `configured_models()` 对外签名不变，调用方 7 处无需修改。
- warm-up 完成前 `configured_models()` 返回空 `Vec`，语义同"尚无配置"，不阻塞请求。
- 插件调 `models.changed` 后立即收到 `null` 返回，不等刷新完成。

## 改动范围

```
apps/desktop/src/plugins/
├── catalog/cache.rs           ← 去掉 15 s TTL：CatalogRefresh::Cached 改为永久命中
├── host_calls.rs              ← 新增 ModelChangeNotifier 类型 + HostContext 字段 + match arm
├── host/mod.rs                ← warm-up task + run_refresh_debouncer + 防抖 + emitter 扩展
└── worker.rs                  ← PluginWorker::new() 新增 notifier 参数（透传）
```

其余文件（`loop_service/inference/`、`backend/catalog.rs`）无需改动，`configured_models()` 对外透明。

现有行数（`wc -l`，含测试和空行）：

| 文件 | 现有行数 | 预计净增 |
|---|---|---|
| `catalog/cache.rs` | 199 | −20（删 TTL 逻辑） |
| `host_calls.rs` | 843 | +40 |
| `host/mod.rs` | 1432 | +80 |
| `worker.rs` | 1847 | +10 |

---

## 分步计划

### Step 1 — `catalog/cache.rs`：去掉 TTL

**目标**：`CatalogRefresh::Cached` 永久命中，不再靠时间失效。

变更：
- 删除 `const LIVE_CATALOG_TTL: Duration`。
- `LiveCatalogEntry` 去掉 `last_attempt: Instant` 字段。
- `CatalogCache::store()` 不再写时间戳。
- `CatalogCache::get()` 去掉 `.filter(|entry| entry.last_attempt.elapsed() < LIVE_CATALOG_TTL)`：有 key 就命中，无 key 就 `None`。
- `CatalogRefresh` enum 保留（`Forced` 还被 `sync_provider_models_for_resource` 和 refresh UI 使用）。
- 更新模块级注释，去掉"TTL cache"措辞。
- 现有测试 `a_forced_refresh_ignores_a_fresh_entry` / `invalidating_one_resource_keeps_its_siblings` 保持有效，无时间依赖断言需要调整。

**验收**：`cargo test -p nsh-app-cursor-byok-next plugins::catalog::cache` 全绿。

---

### Step 2 — `host_calls.rs`：新增 `models.changed` 能力

**目标**：插件可以通过 `host.models.changed(params)` 触发 host 刷新指定 provider 的 catalog。

新增类型（放在 `ViewEmitter` 类型定义旁边）：

```rust
/// Notifier a plugin invokes when its model catalog has changed.
/// (plugin_id, provider_id, resource_ids)
pub(super) type ModelChangeNotifier =
    Arc<dyn Fn(&str, &str, Option<Vec<String>>) -> Result<()> + Send + Sync>;
```

`HostContext` 新增字段：

```rust
models_notifier: Option<ModelChangeNotifier>,
```

新增 builder 方法：

```rust
pub(super) fn with_models_notifier(mut self, notifier: ModelChangeNotifier) -> Self {
    self.models_notifier = Some(notifier);
    self
}
```

`HostContext::call()` match 新增 arm（放在 `"view.emit"` 之后）：

```rust
"models.changed" => self.notify_models_changed(&params),
```

实现 `notify_models_changed`：

```rust
fn notify_models_changed(&self, params: &Value) -> Result<Value> {
    let provider_id = required_param_str(params, "providerId")?;
    if provider_id.is_empty() {
        return Err(Error::Protocol("models.changed: providerId must not be empty".into()));
    }
    let resource_ids: Option<Vec<String>> = params
        .get("resourceIds")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        });
    if let Some(notifier) = &self.models_notifier {
        notifier(&self.plugin_id, provider_id, resource_ids)?;
    }
    Ok(Value::Null)
}
```

**验收**：`cargo check -p nsh-app-cursor-byok-next` 通过；无 clippy 告警。

---

### Step 3 — `host/mod.rs`：warm-up + debouncer + notifier 注入

**目标**：
1. `PluginHost::managed()` 返回前 spawn warm-up 和 debouncer 两个后台 task。
2. 插件调 `models.changed` 后，notifier 闭包写入 `refresh_pending` 并触发 debouncer。

#### `HostInner` 新增字段

```rust
/// Pending push-driven catalog refresh requests, keyed by (plugin_id, provider_id).
/// Value is the resource id filter: Some(ids) means only those resources,
/// None means all resources for the provider.
refresh_pending: parking_lot::Mutex<HashMap<(String, String), Option<Vec<String>>>>,
refresh_notify: tokio::sync::Notify,
```

`HostInner` 构造（`new()` 末尾 HostInner 字面量）补：

```rust
refresh_pending: parking_lot::Mutex::new(HashMap::new()),
refresh_notify: tokio::sync::Notify::new(),
```

#### `PluginHost::managed()` 修改

```rust
pub fn managed() -> Result<Self> {
    let data_dir = crate::storage::data_dir()?;
    let host = Self::new(
        PluginCatalog::managed()?,
        PluginDataStore::at(data_dir.join("plugins").join(HOST_DATA_DIR))?,
    );
    let warm = host.clone();
    tokio::spawn(async move { warm.warm_up_catalogs().await });
    let debouncer = host.clone();
    tokio::spawn(async move { debouncer.run_refresh_debouncer().await });
    Ok(host)
}
```

#### 新方法 `warm_up_catalogs`（私有）

```rust
async fn warm_up_catalogs(&self) {
    let entries = self.entries().await;
    for entry in &entries {
        for provider in &entry.providers {
            if !self.provider_configured(entry, provider).await {
                continue;
            }
            self.provider_models(entry, provider, CatalogRefresh::Forced, None).await;
        }
    }
}
```

#### 新方法 `run_refresh_debouncer`（私有）

```rust
async fn run_refresh_debouncer(&self) {
    const DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(1_500);
    loop {
        self.inner.refresh_notify.notified().await;
        tokio::time::sleep(DEBOUNCE).await;
        let pending = std::mem::take(
            &mut *self.inner.refresh_pending.lock()
        );
        for ((plugin_id, provider_id), resource_ids) in pending {
            let Ok(entry) = self.find_entry(&plugin_id).await else {
                continue;
            };
            let Some(provider) = entry.providers.iter()
                .find(|p| p.id() == provider_id) else {
                continue;
            };
            let only: Option<HashSet<String>> = resource_ids
                .map(|ids| ids.into_iter().collect());
            self.provider_models(
                &entry, provider, CatalogRefresh::Forced, only.as_ref()
            ).await;
        }
    }
}
```

#### `worker()` 扩展：注入 `ModelChangeNotifier`

在现有 `emitter` 构造之后，追加 notifier 构造：

```rust
let notifier_weak = Arc::downgrade(&self.inner);
let notifier: ModelChangeNotifier = Arc::new(
    move |plugin_id: &str, provider_id: &str, resource_ids: Option<Vec<String>>| {
        let Some(inner) = notifier_weak.upgrade() else {
            return Ok(());
        };
        let key = (plugin_id.to_owned(), provider_id.to_owned());
        inner.refresh_pending.lock()
            .entry(key)
            .or_insert(resource_ids);
        inner.refresh_notify.notify_one();
        Ok(())
    },
);
```

`PluginWorker::new(...)` 调用末尾追加 `Some(notifier)`（Step 4 配套）。

注意事项：
- `notifier` 闭包持有 `Weak<HostInner>`，不延长 host 生命周期。
- `parking_lot::Mutex::lock()` 是同步的，可在异步上下文调用而不阻塞 executor。
- `refresh_pending` 中同一 key 只保留"第一次"的 `resource_ids`；若一次通知带 `resourceIds`、之后又来不带的（全量），用 `entry(...).and_modify(|v| *v = None).or_insert(None)` 升级为全量。

**验收**：
- `cargo check` 通过。
- 配置 Magpie 后 `nsh run`，日志中可见 warm-up 条目，之后 `configured_models()` 在 RunInference 路径不再调用 `worker.invoke`。

---

### Step 4 — `worker.rs`：透传 notifier

**目标**：`PluginWorker::new()` 新增参数，透传给 `HostContext`。

变更：
- `PluginWorker::new()` 末尾加参数 `models_notifier: Option<ModelChangeNotifier>`（`host_calls::ModelChangeNotifier`，需 `use`）。
- 构造 `HostContext` 后追加：
  ```rust
  if let Some(notifier) = models_notifier {
      host = host.with_models_notifier(notifier);
  }
  ```
- `host/mod.rs` 的 `worker()` 调用点传入 Step 3 构造的 `Some(notifier)`。
- 测试中直接构造 `PluginWorker` 的调用点（`worker.rs` 内部测试）补 `None`。

**验收**：`cargo test --workspace` 全绿；`cargo clippy --workspace --all-targets --all-features -- -D warnings` 全绿。

---

## 差异说明

| 点 | 现有实现 | 新实现 | 原因 |
|---|---|---|---|
| 模型列表刷新时机 | 按 15 s TTL 在请求路径上按需重拉 | 启动预填 + 插件推送 + resource 变更三条路径 | 消除 RunInference 上的 VM 穿透 |
| TTL | 15 s | 去掉 | 推送驱动后 TTL 变成噪音 |
| 通知接口 | 无 | `models.changed(providerId, resourceIds?)` host 能力 | 新增 |
| warm-up 阻塞性 | 无此概念 | 后台 task，不阻塞 `managed()` | 启动延迟可接受；首次 `configured_models()` 可能返回空 |
| 防抖 | 无 | 1.5 s 合并同一 (plugin, provider) 的通知 | 防插件高频调用导致重复拉取 |

## 不变量检查

1. **启用前 CA 必须 Ready** — 本改动不涉及 CA 或 harness，不变。
2. **状态只读接口不返回错误** — `configured_models()` 仍然 best-effort，warm-up 和 debouncer 失败只记日志。
3. **清理残留只认托管签名** — 不涉及。
4. **用户可见文案只放 locales/** — 无新 UI 文案。
5. **不变量 7**：`configured_models()` 在 warm-up 未完成时返回空，不抛错，`degraded` 由 UI 展示，不影响 Cursor 启动。
