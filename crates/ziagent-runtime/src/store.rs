//! 极简纯 Rust 实体/资源存储与零反射 JSONL 持久化注册表。

use std::any::{Any, TypeId};
use std::collections::{BTreeMap, BTreeSet, HashMap};

use indexmap::IndexMap;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 轻量级单调实体句柄。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Entity(pub u64);

impl Entity {
    pub const PLACEHOLDER: Self = Self(0);

    pub fn index(self) -> u64 {
        self.0
    }
}

/// 分叉（fork）时已保存组件的继承策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForkRule {
    /// 深拷贝原 Agent 的组件值。
    Copy,
    /// 在分叉 Agent 上重置为默认值。
    Reset,
    /// 不复制到分叉 Agent。
    Never,
}

/// 纯 `serde_json` 组件/资源编解码器（零反射显式注册）。
pub(crate) struct SavedCodec {
    pub default_key: String,
    pub is_resource: bool,
    pub serialize_entity: fn(&EntityStore, Entity) -> Option<Result<Value, serde_json::Error>>,
    pub deserialize_entity: fn(&mut EntityStore, Entity, &Value) -> Result<(), String>,
    pub serialize_resource: fn(&EntityStore) -> Option<Result<Value, serde_json::Error>>,
    pub deserialize_resource: fn(&mut EntityStore, &Value) -> Result<(), String>,
    pub fork_apply: fn(&mut EntityStore, Entity, Entity),
}

/// 持久化键别名表（兼容旧 `ziagent-session/4` JSONL 键名）。
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct SavedKeys {
    keys: BTreeMap<String, String>,
    paths: BTreeMap<String, String>,
    listed: BTreeSet<String>,
}

impl SavedKeys {
    pub fn add(&mut self, path: &str, key: &str) -> Result<(), String> {
        match (self.paths.get(key), self.keys.get(path)) {
            (Some(taken), _) if taken != path => {
                Err(format!("the saved key `{key}` is taken by `{taken}`"))
            }
            (_, Some(other)) if other != key => {
                Err(format!("`{path}` is saved under `{other}` already"))
            }
            _ => {
                self.keys.insert(path.to_owned(), key.to_owned());
                self.paths.insert(key.to_owned(), path.to_owned());
                Ok(())
            }
        }
    }

    pub fn list(&mut self, key: &str) {
        self.listed.insert(key.to_owned());
    }

    pub fn key<'a>(&'a self, path: &'a str) -> Option<&'a str> {
        self.keys.get(path).map(String::as_str)
    }

    pub fn path<'a>(&'a self, key: &'a str) -> Option<&'a str> {
        self.paths.get(key).map(String::as_str)
    }

    pub fn is_listed(&self, key: &str) -> bool {
        self.listed.contains(key)
    }

    pub fn listed(&self) -> &BTreeSet<String> {
        &self.listed
    }
}

#[derive(Default)]
struct EntitySlot {
    components: HashMap<TypeId, Box<dyn Any + Send + Sync>>,
}

/// 极简纯 Rust 实体 + 单例资源 + 脏追踪存储，完全 `Send + Sync`。
#[derive(Default)]
pub struct EntityStore {
    next_id: u64,
    entities: IndexMap<Entity, EntitySlot>,
    resources: HashMap<TypeId, Box<dyn Any + Send + Sync>>,
    codecs: Vec<SavedCodec>,
    codec_by_type: HashMap<TypeId, usize>,
    codec_by_key: HashMap<String, usize>,
    pub saved_keys: SavedKeys,
    pub(crate) dirty_components: BTreeSet<(Entity, TypeId)>,
    pub(crate) removed_components: BTreeSet<(Entity, TypeId)>,
    pub(crate) dirty_resources: BTreeSet<TypeId>,
    pub(crate) newly_spawned: BTreeSet<Entity>,
    /// 未知插件的持久化键值原样保留，避免升级/降级丢数据。
    pub unknown_entity_saved: HashMap<Entity, BTreeMap<String, Value>>,
    pub unknown_session_saved: BTreeMap<String, Value>,
}

impl EntityStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn spawn(&mut self) -> Entity {
        self.next_id += 1;
        let entity = Entity(self.next_id);
        self.entities.insert(entity, EntitySlot::default());
        self.newly_spawned.insert(entity);
        entity
    }

    pub fn despawn(&mut self, entity: Entity) -> bool {
        self.newly_spawned.remove(&entity);
        self.dirty_components.retain(|(e, _)| *e != entity);
        self.removed_components.retain(|(e, _)| *e != entity);
        self.unknown_entity_saved.remove(&entity);
        self.entities.shift_remove(&entity).is_some()
    }

    pub fn contains(&self, entity: Entity) -> bool {
        self.entities.contains_key(&entity)
    }

    pub fn insert<T: Send + Sync + 'static>(&mut self, entity: Entity, value: T) -> bool {
        let Some(slot) = self.entities.get_mut(&entity) else {
            return false;
        };
        let tid = TypeId::of::<T>();
        slot.components.insert(tid, Box::new(value));
        if self.codec_by_type.contains_key(&tid) {
            self.removed_components.remove(&(entity, tid));
            self.dirty_components.insert((entity, tid));
        }
        true
    }

    /// 静默写入（用于从会话日志恢复时不重复触发脏标记）。
    pub(crate) fn insert_clean<T: Send + Sync + 'static>(&mut self, entity: Entity, value: T) -> bool {
        let Some(slot) = self.entities.get_mut(&entity) else {
            return false;
        };
        slot.components.insert(TypeId::of::<T>(), Box::new(value));
        true
    }

    pub fn get<T: 'static>(&self, entity: Entity) -> Option<&T> {
        self.entities
            .get(&entity)?
            .components
            .get(&TypeId::of::<T>())?
            .downcast_ref::<T>()
    }

    pub fn get_mut<T: 'static>(&mut self, entity: Entity) -> Option<&mut T> {
        let tid = TypeId::of::<T>();
        let tracked = self.codec_by_type.contains_key(&tid);
        let value = self
            .entities
            .get_mut(&entity)?
            .components
            .get_mut(&tid)?
            .downcast_mut::<T>()?;
        if tracked {
            self.dirty_components.insert((entity, tid));
        }
        Some(value)
    }

    /// 获取可变引用但不触发持久化脏标记（用于只读缓存或内部回写）。
    pub fn get_mut_untracked<T: 'static>(&mut self, entity: Entity) -> Option<&mut T> {
        self.entities
            .get_mut(&entity)?
            .components
            .get_mut(&TypeId::of::<T>())?
            .downcast_mut::<T>()
    }

    pub fn remove<T: 'static>(&mut self, entity: Entity) -> Option<T> {
        let tid = TypeId::of::<T>();
        let removed = self
            .entities
            .get_mut(&entity)?
            .components
            .remove(&tid)
            .and_then(|b| b.downcast::<T>().ok())
            .map(|b| *b);
        if removed.is_some() && self.codec_by_type.contains_key(&tid) {
            self.dirty_components.remove(&(entity, tid));
            self.removed_components.insert((entity, tid));
        }
        removed
    }

    pub fn has<T: 'static>(&self, entity: Entity) -> bool {
        self.entities
            .get(&entity)
            .is_some_and(|slot| slot.components.contains_key(&TypeId::of::<T>()))
    }

    pub fn entities_with<T: 'static>(&self) -> Vec<Entity> {
        let tid = TypeId::of::<T>();
        self.entities
            .iter()
            .filter_map(|(&e, slot)| slot.components.contains_key(&tid).then_some(e))
            .collect()
    }

    pub fn insert_resource<R: Send + Sync + 'static>(&mut self, value: R) {
        let tid = TypeId::of::<R>();
        self.resources.insert(tid, Box::new(value));
        if self.codec_by_type.contains_key(&tid) {
            self.dirty_resources.insert(tid);
        }
    }

    pub(crate) fn insert_resource_clean<R: Send + Sync + 'static>(&mut self, value: R) {
        self.resources.insert(TypeId::of::<R>(), Box::new(value));
    }

    pub fn init_resource<R: Default + Send + Sync + 'static>(&mut self) {
        let tid = TypeId::of::<R>();
        self.resources.entry(tid).or_insert_with(|| Box::new(R::default()));
    }

    pub fn resource<R: 'static>(&self) -> &R {
        self.get_resource::<R>()
            .unwrap_or_else(|| panic!("missing resource {}", std::any::type_name::<R>()))
    }

    pub fn resource_mut<R: 'static>(&mut self) -> &mut R {
        self.get_resource_mut::<R>()
            .unwrap_or_else(|| panic!("missing resource {}", std::any::type_name::<R>()))
    }

    pub fn get_resource<R: 'static>(&self) -> Option<&R> {
        self.resources
            .get(&TypeId::of::<R>())?
            .downcast_ref::<R>()
    }

    pub fn get_resource_mut<R: 'static>(&mut self) -> Option<&mut R> {
        let tid = TypeId::of::<R>();
        let tracked = self.codec_by_type.contains_key(&tid);
        let value = self.resources.get_mut(&tid)?.downcast_mut::<R>()?;
        if tracked {
            self.dirty_resources.insert(tid);
        }
        Some(value)
    }

    pub fn remove_resource<R: 'static>(&mut self) -> Option<R> {
        self.resources
            .remove(&TypeId::of::<R>())
            .and_then(|b| b.downcast::<R>().ok())
            .map(|b| *b)
    }

    /// 注册需要写入 `ziagent-session/4` JSONL 的 Agent 组件（`ForkRule::Copy` / `Never`）。
    pub fn register_saved_component<T>(&mut self, key: impl Into<String>, fork: ForkRule)
    where
        T: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    {
        let fork_apply: fn(&mut EntityStore, Entity, Entity) = match fork {
            ForkRule::Copy => |store, from, to| {
                if let Some(val) = store.get::<T>(from).cloned() {
                    store.insert(to, val);
                }
            },
            ForkRule::Never | ForkRule::Reset => |store, _from, to| {
                store.remove::<T>(to);
            },
        };
        self.register_saved_component_with_fork::<T>(key, fork_apply);
    }

    /// 注册分叉时重置为 `T::default()` 的组件（例如 `LastUsage`）。
    pub fn register_saved_component_reset<T>(&mut self, key: impl Into<String>)
    where
        T: Clone + Default + Serialize + DeserializeOwned + Send + Sync + 'static,
    {
        self.register_saved_component_with_fork::<T>(key, |store, _from, to| {
            store.insert(to, T::default());
        });
    }

    fn register_saved_component_with_fork<T>(
        &mut self,
        key: impl Into<String>,
        fork_apply: fn(&mut EntityStore, Entity, Entity),
    ) where
        T: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    {
        let key = key.into();
        let codec = SavedCodec {
            default_key: key.clone(),
            is_resource: false,
            serialize_entity: |store, e| store.get::<T>(e).map(serde_json::to_value),
            deserialize_entity: |store, e, val| {
                let parsed: T = serde_json::from_value(val.clone())
                    .map_err(|err| format!("its saved value no longer fits: {err}"))?;
                store.insert_clean(e, parsed);
                Ok(())
            },
            serialize_resource: |store| store.get_resource::<T>().map(serde_json::to_value),
            deserialize_resource: |store, val| {
                let parsed: T = serde_json::from_value(val.clone())
                    .map_err(|err| format!("its saved value no longer fits: {err}"))?;
                store.insert_resource_clean(parsed);
                Ok(())
            },
            fork_apply,
        };
        self.register_codec(TypeId::of::<T>(), key, codec);
    }

    /// 注册会话级持久化资源（如 `SessionIdentity`）。
    pub fn register_saved_resource<R>(&mut self, key: impl Into<String>)
    where
        R: Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    {
        let key = key.into();
        let tid = TypeId::of::<R>();
        let codec = SavedCodec {
            default_key: key.clone(),
            is_resource: true,
            serialize_entity: |_, _| None,
            deserialize_entity: |_, _, _| Err("not an entity component".into()),
            serialize_resource: |store| store.get_resource::<R>().map(serde_json::to_value),
            deserialize_resource: |store, val| {
                let parsed: R = serde_json::from_value(val.clone())
                    .map_err(|err| format!("its saved value no longer fits: {err}"))?;
                store.insert_resource_clean(parsed);
                Ok(())
            },
            fork_apply: |_, _, _| {},
        };
        self.register_codec(tid, key, codec);
    }

    fn register_codec(&mut self, tid: TypeId, key: String, codec: SavedCodec) {
        if let Some(&idx) = self.codec_by_type.get(&tid) {
            self.codecs[idx] = codec;
            self.codec_by_key.insert(key, idx);
            return;
        }
        let idx = self.codecs.len();
        self.codecs.push(codec);
        self.codec_by_type.insert(tid, idx);
        self.codec_by_key.insert(key, idx);
    }

    /// 为已有注册类型添加额外历史兼容键名（读取时可命中同一编解码器）。
    pub fn alias_saved_key(&mut self, canonical_key: &str, alias: &str) {
        if let Some(&idx) = self.codec_by_key.get(canonical_key) {
            self.codec_by_key.insert(alias.to_owned(), idx);
        }
    }

    pub(crate) fn codec_for_type(&self, tid: TypeId) -> Option<&SavedCodec> {
        self.codec_by_type.get(&tid).map(|&i| &self.codecs[i])
    }

    pub(crate) fn codec_for_key(&self, key: &str) -> Option<&SavedCodec> {
        let resolved = self.saved_keys.path(key).unwrap_or(key);
        self.codec_by_key
            .get(key)
            .or_else(|| self.codec_by_key.get(resolved))
            .map(|&i| &self.codecs[i])
    }

    pub(crate) fn saved_key_name<'a>(&'a self, codec: &'a SavedCodec) -> &'a str {
        self.saved_keys
            .key(&codec.default_key)
            .unwrap_or(codec.default_key.as_str())
    }

    pub(crate) fn all_codecs(&self) -> &[SavedCodec] {
        &self.codecs
    }

    pub(crate) fn mark_all_saved_dirty(&mut self, entity: Entity) {
        let Some(slot) = self.entities.get(&entity) else {
            return;
        };
        let tids: Vec<TypeId> = slot
            .components
            .keys()
            .copied()
            .filter(|tid| self.codec_by_type.contains_key(tid))
            .collect();
        for tid in tids {
            self.dirty_components.insert((entity, tid));
        }
    }
}
