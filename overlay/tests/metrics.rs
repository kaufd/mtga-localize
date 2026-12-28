use std::time::Duration;

use overlay::metrics::summarize;

#[test]
fn percentile() {
    assert!(summarize(&[]).is_none());

    let samples: Vec<_> = (1..=50).map(Duration::from_millis).collect();
    let stats = summarize(&samples).unwrap();
    assert_eq!(stats.count, 50);
    assert_eq!(stats.median, Duration::from_millis(25));
    assert_eq!(stats.p95.as_millis(), 48);
}
