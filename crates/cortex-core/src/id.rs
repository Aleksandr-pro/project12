//! Unique identifiers: `prefix-hex`.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::time::now;

static COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Id(pub String);

impl Id {
    pub fn new(prefix: &str) -> Id {
        let t = now().millis() as u64;
        let c = COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut h = RandomState::new().build_hasher();
        h.write_u64(t);
        h.write_u64(c);
        let r = h.finish();
        Id(format!("{}-{:016x}{:08x}", prefix, r, c))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Id {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn unique() {
        let mut set = HashSet::new();
        for _ in 0..10_000 {
            set.insert(Id::new("t"));
        }
        assert_eq!(set.len(), 10_000);
    }

    #[test]
    fn keeps_prefix() {
        assert!(Id::new("unit").as_str().starts_with("unit-"));
    }
}
