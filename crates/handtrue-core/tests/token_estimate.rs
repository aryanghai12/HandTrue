//! `text::estimate_tokens` against measured token counts.

/// The estimate a handoff is budgeted with must stay at or above what the real
/// tokenizer charges, or a handoff exceeds its limit without anyone noticing.
///
/// The fixtures are ten state blocks Claude Code actually
/// received during the v0.1 benchmarks, alongside the token count each one
/// really cost — measured, not modelled, by differencing billed input tokens
/// between two otherwise identical minimal sessions.
#[test]
fn estimator_is_above_real_tokenizer_counts() {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/tokenizer");
    let measured: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("measured.json")).expect("measured"),
    )
    .expect("json");
    let mut checked = 0;
    for (name, entry) in measured.as_object().expect("object") {
        let text = std::fs::read_to_string(dir.join(name)).expect("fixture");
        let real = entry["measured_tokens"].as_u64().expect("count") as u32;
        let est = handtrue_core::text::estimate_tokens(&text);
        assert!(
            est >= real,
            "{name}: estimate {est} is below the {real} tokens it really costs"
        );
        assert!(
            est <= real + real / 4,
            "{name}: estimate {est} overshoots {real} by more than a quarter, \
             which spends budget the handoff could have used"
        );
        checked += 1;
    }
    assert_eq!(checked, 10);
}
