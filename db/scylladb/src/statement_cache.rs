use std::sync::{PoisonError, RwLock};

use ahash::{HashMap, HashMapExt};

/// Statement cache with a hard upper limit.
///
/// `scylla::CachingSession` only evicts when `len == max_capacity`. Two tasks
/// that insert at the same time can push it past the limit, after which it never
/// evicts again and grows without bound. Here the check and the insertion happen
/// under the same lock, so the limit always holds.
pub(crate) struct StatementCache<V> {
    max_capacity: usize,
    entries: RwLock<HashMap<String, V>>,
}

impl<V: Clone> StatementCache<V> {
    pub(crate) fn new(max_capacity: usize) -> Self {
        Self {
            max_capacity: max_capacity.max(1),
            entries: RwLock::new(HashMap::new()),
        }
    }

    pub(crate) fn get(&self, query: &str) -> Option<V> {
        self.entries
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(query)
            .cloned()
    }

    pub(crate) fn insert(&self, query: &str, statement: V) {
        let mut entries = self
            .entries
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if !entries.contains_key(query) {
            while entries.len() >= self.max_capacity {
                let Some(evicted) = entries.keys().next().cloned() else {
                    break;
                };
                entries.remove(&evicted);
            }
        }
        entries.insert(query.to_owned(), statement);
    }

    pub(crate) fn clear(&self) {
        self.entries
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, thread};

    use super::StatementCache;

    fn len(cache: &StatementCache<usize>) -> usize {
        cache.entries.read().unwrap().len()
    }

    #[test]
    fn returns_cached_statement_until_cleared() {
        let cache = StatementCache::new(2);
        cache.insert("a", 1);
        assert_eq!(cache.get("a"), Some(1));
        cache.clear();
        assert_eq!(cache.get("a"), None);
    }

    #[test]
    fn replacing_an_entry_does_not_evict_another() {
        let cache = StatementCache::new(2);
        cache.insert("a", 1);
        cache.insert("b", 2);
        cache.insert("a", 3);
        assert_eq!(cache.get("a"), Some(3));
        assert_eq!(cache.get("b"), Some(2));
    }

    #[test]
    fn never_exceeds_capacity_with_concurrent_inserts() {
        let cache = Arc::new(StatementCache::new(16));
        let handles: Vec<_> = (0..8)
            .map(|worker| {
                let cache = cache.clone();
                thread::spawn(move || {
                    for i in 0..2_000 {
                        cache.insert(&format!("{worker}-{i}"), i);
                        assert!(len(&cache) <= 16);
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(len(&cache), 16);
    }
}
