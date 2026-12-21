use std::time::Duration;

// Request size includes tool definitions and is a tokenizer-independent estimate.
pub fn components(
    policy: routing_policy::settings::Policy,
    bytes: usize,
    other_requests: usize,
    delay: u64,
) -> [u64; 4] {
    let steps = (bytes / policy.step_bytes).min(policy.maximum as usize) as u64;
    [
        policy.minimum,
        steps * policy.step,
        policy.peer * other_requests.min(policy.peer_limit) as u64,
        delay.min(policy.delay_limit),
    ]
}

pub fn allowance(policy: routing_policy::settings::Policy, parts: [u64; 4]) -> Duration {
    Duration::from_secs(parts.iter().sum::<u64>().min(policy.maximum))
}

#[test]
fn size_and_load_are_bounded() {
    for (size, peers, seconds) in [
        (0, 0, 60),
        (700000, 0, 135),
        (700000, 2, 155),
        (usize::MAX, usize::MAX, 180),
    ] {
        assert_eq!(
            allowance(
                crate::test_policy(),
                components(crate::test_policy(), size, peers, 0)
            ),
            Duration::from_secs(seconds)
        );
    }
}
