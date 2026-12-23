use crate::js;
use futures_util::future::{BoxFuture, FutureExt, Shared};
use indexmap::IndexMap;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

struct Entry<V> {
    value: V,
    expires: i64,
}

pub struct Cache<V> {
    map: Mutex<IndexMap<String, Entry<V>>>,
    max: usize,
}

impl<V: Clone> Cache<V> {
    pub fn new(max: usize) -> Self {
        Self { map: Mutex::new(IndexMap::new()), max }
    }

    pub fn get(&self, key: &str) -> Option<V> {
        let mut map = lock(&self.map);
        let entry = map.get(key)?;
        if js::now_ms() >= entry.expires {
            map.shift_remove(key);
            return None;
        }
        Some(entry.value.clone())
    }

    pub fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    pub fn set(&self, key: impl Into<String>, value: V) {
        self.set_until(key, value, i64::MAX);
    }

    pub fn set_for(&self, key: impl Into<String>, value: V, ttl_ms: i64) {
        self.set_until(key, value, js::now_ms() + ttl_ms);
    }

    fn set_until(&self, key: impl Into<String>, value: V, expires: i64) {
        let mut map = lock(&self.map);
        map.insert(key.into(), Entry { value, expires });
        while map.len() > self.max {
            map.shift_remove_index(0);
        }
    }

    pub fn remove(&self, key: &str) -> bool {
        lock(&self.map).shift_remove(key).is_some()
    }

    pub fn clear(&self) {
        lock(&self.map).clear();
    }

    pub fn len(&self) -> usize {
        lock(&self.map).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn retain(&self, mut keep: impl FnMut(&str, &V) -> bool) {
        lock(&self.map).retain(|k, e| keep(k, &e.value));
    }

    pub fn trim(&self, max: usize) {
        let now = js::now_ms();
        let mut map = lock(&self.map);
        map.retain(|_, e| now < e.expires);
        while map.len() > max {
            map.shift_remove_index(0);
        }
    }
}

type Pending<V> = Shared<BoxFuture<'static, V>>;

pub struct Memo<V: Clone> {
    ready: Cache<V>,
    pending: Arc<Mutex<IndexMap<String, Pending<V>>>>,
}

impl<V: Clone + Send + Sync + 'static> Memo<V> {
    pub fn new(max: usize) -> Self {
        Self { ready: Cache::new(max), pending: Arc::default() }
    }

    pub async fn get_or<F>(&'static self, key: &str, make: impl FnOnce() -> F) -> V
    where
        F: Future<Output = (V, Option<i64>)> + Send + 'static,
    {
        if let Some(hit) = self.ready.get(key) {
            return hit;
        }
        let shared = {
            let mut pending = lock(&self.pending);
            if let Some(job) = pending.get(key) {
                job.clone()
            } else {
                let work = make();
                let name = key.to_string();
                let job = async move {
                    let (value, ttl) = work.await;
                    if let Some(ttl) = ttl {
                        self.ready.set_for(name.clone(), value.clone(), ttl);
                    }
                    lock(&self.pending).shift_remove(&name);
                    value
                }
                .boxed()
                .shared();
                pending.insert(key.to_string(), job.clone());
                tokio::spawn(job.clone());
                job
            }
        };
        shared.await
    }

    pub fn peek(&self, key: &str) -> Option<V> {
        self.ready.get(key)
    }

    pub fn clear(&self) {
        self.ready.clear();
    }

    pub fn remove(&self, key: &str) {
        self.ready.remove(key);
    }
}
