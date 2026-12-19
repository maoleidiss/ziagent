use std::any::Any;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::ToolExecutionError;
use crate::conversation::CallRef;

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct ToolContext {
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "crate::naming::deserialize_slots"
    )]
    #[cfg(test)]
    pub(crate) inbound: BTreeMap<String, serde_json::Value>,
    #[cfg(not(test))]
    inbound: BTreeMap<String, serde_json::Value>,
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "crate::naming::deserialize_slots"
    )]
    result: BTreeMap<String, serde_json::Value>,

    #[serde(skip)]
    scopes: Vec<std::sync::Arc<dyn Any + Send + Sync>>,
}

#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ToolResultContext(
    #[serde(deserialize_with = "crate::naming::deserialize_slots")]
    BTreeMap<String, serde_json::Value>,
);

impl std::fmt::Debug for ToolResultContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("ToolResultContext")
            .field(&self.0.keys().collect::<Vec<_>>())
            .finish()
    }
}

const AT: &str = "ziagent.at";

impl ToolResultContext {
    pub fn get<T: ContextValue>(&self) -> Result<Option<T>, ToolContextError> {
        get_slot(&self.0)
    }

    pub fn insert<T: ContextValue>(&mut self, value: T) -> Result<Option<T>, ToolContextError> {
        insert_slot(&mut self.0, value)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// 剥离 `FilesChanged[*].before_text`（整文件编辑前快照，生产路径与前端均不读取）以回收内存。
    pub fn strip_before_text(&mut self) -> usize {
        let Ok(Some(mut changed)) = get_slot::<super::FilesChanged>(&self.0) else {
            return 0;
        };
        let mut freed = 0usize;
        for change in &mut changed.0 {
            if let Some(bt) = change.before_text.take() {
                freed = freed.saturating_add(bt.len());
            }
        }
        if freed > 0 {
            let _ = insert_slot(&mut self.0, changed);
        }
        freed
    }

    pub fn values(&self) -> impl Iterator<Item = &serde_json::Value> {
        self.0.values()
    }

    pub fn at(&self) -> Option<CallRef> {
        CallRef::deserialize(self.0.get(AT)?).ok()
    }

    #[must_use]
    pub fn with_at(mut self, at: CallRef) -> Self {
        if let Ok(value) = serde_json::to_value(at) {
            self.0.insert(AT.to_owned(), value);
        }
        self
    }

    #[must_use]
    pub fn kept(&self, max_bytes: usize) -> Self {
        let mut kept = self.0.clone();
        if let Ok(Some(mut changed)) = get_slot::<super::FilesChanged>(&kept) {
            for change in &mut changed.0 {
                change.before_text = None;
            }

            insert_slot(&mut kept, changed).ok();
        }

        let mut sized: Vec<(usize, String, serde_json::Value)> = kept
            .into_iter()
            .filter_map(|(key, value)| {
                let key_size = serde_json::to_vec(&key).ok()?.len();
                let size = serde_json::to_vec(&value).ok()?.len();
                Some((key_size.saturating_add(size).saturating_add(2), key, value))
            })
            .collect();
        sized.sort_by_key(|(size, ..)| *size);
        let mut room = max_bytes.saturating_sub(2);
        let mut fits = BTreeMap::new();
        for (size, key, value) in sized {
            if size <= room {
                room = room.saturating_sub(size);
                fits.insert(key, value);
            }
        }
        Self(fits)
    }
}

impl PartialEq for ToolContext {
    fn eq(&self, other: &Self) -> bool {
        self.inbound == other.inbound && self.result == other.result
    }
}

impl Eq for ToolContext {}

#[diagnostic::on_unimplemented(
    message = "`{Self}` declares no `ToolContext` key",
    label = "not a `ContextValue`",
    note = "derive it (`#[derive(ziagent::ContextValue)]`, optionally `#[context(key = \"…\")]`) or write `impl ContextValue for {Self} {{ const KEY: &'static str = \"…\"; }}`; a bare `String`, integer or `serde_json::Value` cannot be stored — wrap it in a newtype"
)]
pub trait ContextValue: Serialize + DeserializeOwned + 'static {
    const KEY: &'static str;
}

fn encode<T: ContextValue>(value: &T) -> Result<serde_json::Value, ToolContextError> {
    serde_json::to_value(value).map_err(|error| ToolContextError::Encode {
        key: T::KEY,
        source: error,
    })
}

fn decode<T: ContextValue>(value: &serde_json::Value) -> Result<T, ToolContextError> {
    T::deserialize(value).map_err(|error| ToolContextError::Decode {
        key: T::KEY,
        source: error,
    })
}

fn insert_slot<T: ContextValue>(
    map: &mut BTreeMap<String, serde_json::Value>,
    value: T,
) -> Result<Option<T>, ToolContextError> {
    let encoded = encode(&value)?;
    Ok(map
        .insert(T::KEY.to_owned(), encoded)
        .and_then(|previous| decode(&previous).ok()))
}

fn get_slot<T: ContextValue>(
    map: &BTreeMap<String, serde_json::Value>,
) -> Result<Option<T>, ToolContextError> {
    map.get(T::KEY).map(decode).transpose()
}

impl ToolContext {
    pub const fn new() -> Self {
        Self {
            inbound: BTreeMap::new(),
            result: BTreeMap::new(),
            scopes: Vec::new(),
        }
    }

    pub fn insert<T: ContextValue>(&mut self, value: T) -> Result<Option<T>, ToolContextError> {
        insert_slot(&mut self.inbound, value)
    }

    pub fn get<T: ContextValue>(&self) -> Result<Option<T>, ToolContextError> {
        get_slot(&self.inbound)
    }

    pub fn require<T: ContextValue>(&self) -> Result<T, ToolContextError> {
        get_slot(&self.inbound)?.ok_or(ToolContextError::Missing(T::KEY))
    }

    pub fn remove<T: ContextValue>(&mut self) -> Result<Option<T>, ToolContextError> {
        self.inbound
            .remove(T::KEY)
            .map(|value| decode(&value))
            .transpose()
    }

    pub fn insert_result<T: ContextValue>(
        &mut self,
        value: T,
    ) -> Result<Option<T>, ToolContextError> {
        insert_slot(&mut self.result, value)
    }

    pub fn result<T: ContextValue>(&self) -> Result<Option<T>, ToolContextError> {
        get_slot(&self.result)
    }

    pub fn contains<T: ContextValue>(&self) -> bool {
        self.inbound.contains_key(T::KEY)
    }

    pub fn is_empty(&self) -> bool {
        self.inbound.is_empty() && self.result.is_empty()
    }

    pub fn for_dispatch(&self) -> Self {
        Self {
            inbound: self.inbound.clone(),
            result: BTreeMap::new(),
            scopes: self.scopes.clone(),
        }
    }

    pub fn with_scope(mut self, scope: std::sync::Arc<dyn Any + Send + Sync>) -> Self {
        self.scopes.push(scope);
        self
    }

    pub fn with_scopes(mut self, scopes: Vec<std::sync::Arc<dyn Any + Send + Sync>>) -> Self {
        self.scopes.extend(scopes);
        self
    }

    pub fn scope<T: Any + Send + Sync>(&self) -> Option<std::sync::Arc<T>> {
        self.scopes
            .iter()
            .find_map(|scope| std::sync::Arc::downcast::<T>(scope.clone()).ok())
    }

    pub fn clear_scope(&mut self) {
        self.scopes.clear();
    }

    pub fn accept_dispatch_result(&mut self, dispatched: Self) {
        self.result = dispatched.result;
    }

    pub fn result_context(&self) -> ToolResultContext {
        ToolResultContext(self.result.clone())
    }

    pub fn into_result_context(self) -> ToolResultContext {
        ToolResultContext(self.result)
    }
}

impl std::fmt::Debug for ToolContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolContext")
            .field("inbound_types", &self.inbound.keys().collect::<Vec<_>>())
            .field("result_types", &self.result.keys().collect::<Vec<_>>())
            .finish()
    }
}

#[derive(Debug, Default)]
pub struct PublishedContext(std::sync::Mutex<Option<ToolContext>>);

impl PublishedContext {
    pub fn new() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self::default())
    }

    pub fn result_context(&self) -> Option<ToolResultContext> {
        crate::lock(&self.0)
            .as_ref()
            .map(ToolContext::result_context)
    }

    pub fn publish(&self, mut context: ToolContext) {
        context.clear_scope();
        *crate::lock(&self.0) = Some(context);
    }

    pub fn insert<T: ContextValue>(&self, value: T) -> Result<Option<T>, ToolContextError> {
        crate::lock(&self.0)
            .get_or_insert_with(ToolContext::new)
            .insert_result(value)
    }

    pub fn take(&self) -> Option<ToolContext> {
        crate::lock(&self.0).take()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ToolContextError {
    #[error("required tool context value `{0}` was not found")]
    Missing(&'static str),

    #[error("tool context value `{key}` could not be encoded: {source}")]
    Encode {
        key: &'static str,

        #[source]
        source: serde_json::Error,
    },

    #[error("tool context value `{key}` could not be decoded: {source}")]
    Decode {
        key: &'static str,

        #[source]
        source: serde_json::Error,
    },
}

impl From<ToolContextError> for ToolExecutionError {
    fn from(error: ToolContextError) -> Self {
        ToolExecutionError::other(error.to_string()).with_source(error)
    }
}

#[derive(Default)]
struct YieldSignalInner {
    requested: std::sync::atomic::AtomicBool,
    callbacks: std::sync::Mutex<Vec<Box<dyn Fn() + Send + Sync>>>,
}

/// 协作式让渡信号：当运行期收到用户 `Steer` 插话时通知长耗时工具主动转后台让出，不强杀底层进程。
#[derive(Clone, Default)]
pub struct YieldSignal(std::sync::Arc<YieldSignalInner>);

impl std::fmt::Debug for YieldSignal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("YieldSignal")
            .field("requested", &self.is_requested())
            .finish()
    }
}

impl YieldSignal {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_requested(&self) -> bool {
        self.0.requested.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn trigger(&self) {
        self.0
            .requested
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let cbs = {
            let mut guard = crate::lock(&self.0.callbacks);
            std::mem::take(&mut *guard)
        };
        for cb in cbs {
            cb();
        }
    }

    pub fn on_trigger(&self, cb: impl Fn() + Send + Sync + 'static) {
        if self.is_requested() {
            cb();
            return;
        }
        let mut guard = crate::lock(&self.0.callbacks);
        if self.is_requested() {
            drop(guard);
            cb();
        } else {
            guard.push(Box::new(cb));
        }
    }
}

/// 工具运行期增量事件发射器（零 Tokio，经 `ToolContext::scope` 注入）：
/// 允许长耗时工具（如 `bash` / `ptc`）将 `OutputChunk` / `Progress` / `Artifact` 实时送入统一 `ToolEventBus`。
#[derive(Clone)]
pub struct ToolEventEmitter(
    std::sync::Arc<dyn Fn(crate::streaming::ToolEvent) + Send + Sync>,
);

impl std::fmt::Debug for ToolEventEmitter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ToolEventEmitter(..)")
    }
}

impl ToolEventEmitter {
    pub fn new(f: impl Fn(crate::streaming::ToolEvent) + Send + Sync + 'static) -> Self {
        Self(std::sync::Arc::new(f))
    }

    pub fn emit(&self, event: crate::streaming::ToolEvent) {
        (self.0)(event);
    }
}

const _: fn() = || {
    fn assert_wire<T: Send + Sync + 'static + Serialize + DeserializeOwned>() {}
    assert_wire::<ToolContext>();
    fn assert_shared<T: Send + Sync + 'static>() {}
    assert_shared::<PublishedContext>();
    assert_shared::<YieldSignal>();
    assert_shared::<ToolEventEmitter>();
};
