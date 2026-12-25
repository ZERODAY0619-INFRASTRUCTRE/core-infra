//! Lightweight SIEVE (NSDI '24) prefix cache for O(1) incremental prefill cost estimation.
//! One-hit prefixes are quickly evicted without reshuffling hot multi-turn session entries.
use std::collections::{HashMap, hash_map::RandomState};
use std::hash::{BuildHasher, Hasher};

const MIN_PREFIX_BYTES: usize = 128;
const SAMPLE_BLOCK_BYTES: usize = 4096;

struct Entry {
    key: (u64, u64),
    prev_bytes: usize,
    visited: bool,
}

pub struct PrefixCache {
    capacity: usize,
    entries: Vec<Entry>,
    index: HashMap<(u64, u64), usize>,
    hand: usize,
}

// Pure lock-free multi-block hash (head, middle, tail) using a caller-owned random seed.
pub fn compute_hash(hasher: &RandomState, prefix: &[u8]) -> Option<u64> {
    if prefix.len() < MIN_PREFIX_BYTES {
        return None;
    }
    let mut h = hasher.build_hasher();
    if prefix.len() <= SAMPLE_BLOCK_BYTES * 3 {
        h.write(prefix);
        return Some(h.finish());
    }
    let mid = (prefix.len() - SAMPLE_BLOCK_BYTES) / 2;
    let tail = prefix.len() - SAMPLE_BLOCK_BYTES;
    for slice in [
        &prefix[..SAMPLE_BLOCK_BYTES],
        &prefix[mid..mid + SAMPLE_BLOCK_BYTES],
        &prefix[tail..],
    ] {
        h.write(slice);
        h.write_u8(0xff);
    }
    Some(h.finish())
}

impl PrefixCache {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            capacity: cap,
            entries: Vec::with_capacity(cap.min(512)),
            index: HashMap::with_capacity(cap.min(512)),
            hand: 0,
        }
    }

    pub fn estimate_prefill_hashed(
        &mut self,
        client_key: u64,
        prefix_hash: u64,
        total_bytes: usize,
        min_delta: usize,
    ) -> (usize, bool) {
        let key = (client_key, prefix_hash);
        if let Some(&slot) = self.index.get(&key) {
            let entry = &mut self.entries[slot];
            let prev_bytes = entry.prev_bytes;
            entry.prev_bytes = total_bytes;
            entry.visited = true;
            if total_bytes >= prev_bytes {
                let delta = (total_bytes - prev_bytes).max(min_delta).min(total_bytes);
                return (delta, true);
            }
            return (total_bytes, false);
        }
        if self.entries.len() < self.capacity {
            let slot = self.entries.len();
            self.entries.push(Entry {
                key,
                prev_bytes: total_bytes,
                visited: false,
            });
            self.index.insert(key, slot);
        } else {
            // SIEVE hand sweep: clear visited bits until finding an unvisited victim slot.
            let len = self.entries.len();
            let mut victim = self.hand % len;
            loop {
                if !self.entries[victim].visited {
                    break;
                }
                self.entries[victim].visited = false;
                victim = (victim + 1) % len;
            }
            let old_key = self.entries[victim].key;
            self.index.remove(&old_key);
            self.entries[victim] = Entry {
                key,
                prev_bytes: total_bytes,
                visited: false,
            };
            self.index.insert(key, victim);
            self.hand = (victim + 1) % len;
        }
        (total_bytes, false)
    }

    #[cfg(test)]
    pub fn estimate_prefill(
        &mut self,
        hasher: &RandomState,
        client_key: u64,
        prefix: &[u8],
        total_bytes: usize,
        min_delta: usize,
    ) -> (usize, bool) {
        let Some(prefix_hash) = compute_hash(hasher, prefix) else {
            return (total_bytes, false);
        };
        self.estimate_prefill_hashed(client_key, prefix_hash, total_bytes, min_delta)
    }
}

#[cfg(test)]
mod tests {
    use super::PrefixCache;
    use std::collections::hash_map::RandomState;

    #[test]
    fn multi_turn_prefix_hit_returns_incremental_delta() {
        let hasher = RandomState::new();
        let mut cache = PrefixCache::new(8);
        let prefix = vec![b'a'; 512];
        let (first, hit1) = cache.estimate_prefill(&hasher, 1, &prefix, 100_000, 16_384);
        assert!(!hit1);
        assert_eq!(first, 100_000);

        let (second, hit2) = cache.estimate_prefill(&hasher, 1, &prefix, 120_000, 16_384);
        assert!(hit2);
        assert_eq!(second, 20_000);

        // Different client does not share prefix cache entry.
        let (other, hit3) = cache.estimate_prefill(&hasher, 2, &prefix, 120_000, 16_384);
        assert!(!hit3);
        assert_eq!(other, 120_000);
    }

    #[test]
    fn shared_system_header_with_different_tail_does_not_collide() {
        let hasher = RandomState::new();
        let mut cache = PrefixCache::new(8);
        let mut a = vec![b's'; 16_384];
        let mut b = a.clone();
        a[15_000..].fill(b'x');
        b[15_000..].fill(b'y');
        let (_, hit1) = cache.estimate_prefill(&hasher, 1, &a, 100_000, 16_384);
        let (cost2, hit2) = cache.estimate_prefill(&hasher, 1, &b, 120_000, 16_384);
        assert!(!hit1);
        assert!(!hit2);
        assert_eq!(cost2, 120_000);
    }

    #[test]
    fn sieve_retains_hot_entry_over_one_hit_scans() {
        let hasher = RandomState::new();
        let mut cache = PrefixCache::new(2);
        let hot = vec![b'h'; 256];
        let scan1 = vec![b'1'; 256];
        let scan2 = vec![b'2'; 256];
        cache.estimate_prefill(&hasher, 1, &hot, 10_000, 1_000);
        cache.estimate_prefill(&hasher, 1, &hot, 12_000, 1_000); // mark hot visited=true
        cache.estimate_prefill(&hasher, 1, &scan1, 10_000, 1_000);
        // Inserting scan2 must evict unvisited scan1, keeping hot.
        cache.estimate_prefill(&hasher, 1, &scan2, 10_000, 1_000);
        let (delta, hit) = cache.estimate_prefill(&hasher, 1, &hot, 14_000, 1_000);
        assert!(hit);
        assert_eq!(delta, 2_000);
    }
}
