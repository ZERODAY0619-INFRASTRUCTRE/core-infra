use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    FirstByte,
    ChunkInterval,
}

// Request size includes tool definitions and is a tokenizer-independent estimate.
// Peer prefill bytes capture GPU contention from large concurrent prefills.
pub fn components(
    policy: routing_policy::settings::Policy,
    phase: Phase,
    bytes: usize,
    other_requests: usize,
    peer_prefill_bytes: usize,
    delay: u64,
) -> [u64; 4] {
    let (minimum, maximum, delay_limit) = match phase {
        Phase::FirstByte => (
            policy.first_byte_minimum,
            policy.first_byte_maximum,
            policy.delay_limit,
        ),
        Phase::ChunkInterval => (policy.minimum, policy.maximum, policy.gap_delay_limit),
    };
    let steps = (bytes / policy.step_bytes).min(maximum as usize) as u64;
    let peer_prefill_steps = peer_prefill_bytes / policy.step_bytes;
    let effective_peers = other_requests
        .max(peer_prefill_steps)
        .min(policy.peer_limit);
    [
        minimum,
        steps * policy.step,
        policy.peer * effective_peers as u64,
        delay.min(delay_limit),
    ]
}

pub fn allowance(
    policy: routing_policy::settings::Policy,
    phase: Phase,
    parts: [u64; 4],
) -> Duration {
    let maximum = match phase {
        Phase::FirstByte => policy.first_byte_maximum,
        Phase::ChunkInterval => policy.maximum,
    };
    Duration::from_secs(parts.iter().sum::<u64>().min(maximum))
}

#[test]
fn size_and_load_are_bounded() {
    let policy = crate::test_policy();
    for (phase, size, peers, peer_bytes, seconds) in [
        (Phase::ChunkInterval, 0, 0, 0, 60),
        (Phase::ChunkInterval, 700000, 0, 0, 135),
        (Phase::ChunkInterval, 700000, 2, 0, 155),
        (Phase::ChunkInterval, usize::MAX, usize::MAX, 0, 180),
        (Phase::FirstByte, 348559, 1, 1133975, 150),
        (Phase::FirstByte, usize::MAX, usize::MAX, usize::MAX, 240),
    ] {
        assert_eq!(
            allowance(
                policy,
                phase,
                components(policy, phase, size, peers, peer_bytes, 0)
            ),
            Duration::from_secs(seconds)
        );
    }
}
