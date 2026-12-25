//! Lightweight LRU prefix cache for estimating incremental prefill cost on multi-turn prompts.
use std::collections::VecDeque;

const MIN_PREFIX_BYTES: usize = 128;
const MAX_HASH_BYTES: usize = 4096;

pub fn hash64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

pub struct PrefixCache {
    capacity: usize,
    entries: VecDeque<(u64, u64, usize)>,
}

impl PrefixCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            entries: VecDeque::with_capacity(capacity.min(512)),
        }
    }

    pub fn estimate_prefill(
        &mut self,
        client_key: u64,
        prefix: &[u8],
        total_bytes: usize,
        min_delta: usize,
    ) -> (usize, bool) {
        if prefix.len() < MIN_PREFIX_BYTES {
            return (total_bytes, false);
        }
        let prefix_hash = hash64(&prefix[..prefix.len().min(MAX_HASH_BYTES)]);
        if let Some(pos) = self
            .entries
            .iter()
            .position(|&(c, h, _)| c == client_key && h == prefix_hash)
        {
            let (_, _, prev_bytes) = self.entries.remove(pos).unwrap();
            self.entries
                .push_back((client_key, prefix_hash, total_bytes));
            if total_bytes >= prev_bytes {
                let delta = (total_bytes - prev_bytes).max(min_delta).min(total_bytes);
                return (delta, true);
            }
            return (total_bytes, false);
        }
        if self.entries.len() >= self.capacity {
            self.entries.pop_front();
        }
        self.entries
            .push_back((client_key, prefix_hash, total_bytes));
        (total_bytes, false)
    }
}

#[cfg(test)]
mod tests {
    use super::PrefixCache;

    #[test]
    fn multi_turn_prefix_hit_returns_incremental_delta() {
        let mut cache = PrefixCache::new(8);
        let prefix = vec![b'a'; 512];
        let (first, hit1) = cache.estimate_prefill(1, &prefix, 100_000, 16_384);
        assert!(!hit1);
        assert_eq!(first, 100_000);

        let (second, hit2) = cache.estimate_prefill(1, &prefix, 120_000, 16_384);
        assert!(hit2);
        assert_eq!(second, 20_000);

        // Different client does not share prefix cache entry.
        let (other, hit3) = cache.estimate_prefill(2, &prefix, 120_000, 16_384);
        assert!(!hit3);
        assert_eq!(other, 120_000);
    }
}
