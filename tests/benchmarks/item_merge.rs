use reddington::model::Payload;
use reddington::workflow_transform::{TransformBinding, apply_transform};
use serde_json::json;
use std::collections::BTreeMap;
use std::time::Instant;

fn main() {
    let binding: TransformBinding = serde_json::from_value(json!({
        "operation": "merge_lists",
        "array_path": ["left"],
        "other_path": ["right"],
        "keys": ["k"],
        "mode": "combine",
        "output_field": "out",
    }))
    .unwrap();
    let input: Payload = serde_json::from_value(json!({
        "left": (0..1200).map(|k| json!({"k": k, "l": 1})).collect::<Vec<_>>(),
        "right": (1050..2250).map(|k| json!({"k": k, "r": 1})).collect::<Vec<_>>(),
    }))
    .unwrap();
    let vars = BTreeMap::new();
    let expected = apply_transform(&binding, &vars, &input).unwrap();
    assert_eq!(expected["out"].as_array().unwrap().len(), 150);
    let payload = serde_json::to_vec(&expected).unwrap();
    assert!(payload.len() <= reddington::model::MAX_PAYLOAD_BYTES);
    std::fs::write(std::env::args().nth(1).unwrap(), payload).unwrap();

    for _ in 0..3 {
        assert_eq!(apply_transform(&binding, &vars, &input).unwrap(), expected);
    }
    let mut samples = Vec::new();
    for _ in 0..21 {
        let start = Instant::now();
        let result = apply_transform(&binding, &vars, &input).unwrap();
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(result, expected);
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "{{\"samples\":21,\"left_rows\":1200,\"right_rows\":1200,\"matched\":150,\"p50_ms\":{:.4},\"p95_ms\":{:.4},\"p99_ms\":{:.4}}}",
        samples[10], samples[19], samples[20],
    );
}
