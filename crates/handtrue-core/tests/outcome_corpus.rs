//! Real runner output, recorded by `scripts/outcome_corpus.py`: a run is only
//! ever a PASS when its tests passed, whatever the command line hides.

use handtrue_core::commands::{classify, outcome, OutcomeInput};
use handtrue_core::model::{CommandKind, Outcome};

#[test]
fn no_recorded_run_is_a_false_pass_or_a_false_failure() {
    let cases: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("fixtures/outcome_corpus.json")).unwrap();
    assert!(cases.len() >= 200, "{} cases", cases.len());
    let mut wrong = Vec::new();
    let mut unclear = Vec::new();
    let mut decidable = 0;
    for c in &cases {
        let text = |k: &str| c[k].as_str().unwrap();
        let (command, truth) = (text("command"), text("truth"));
        let failed = c["exit"].as_i64().unwrap() != 0;
        let output = format!("{}\n{}", text("stdout"), text("stderr"));
        assert_eq!(classify(command).kind, CommandKind::Test, "{command}");
        let got = outcome(OutcomeInput {
            kind: CommandKind::Test,
            command,
            failure_event: failed,
            success_event: !failed,
            exit_code: None,
            interrupted: false,
            background: false,
            output: &output,
        });
        match (truth, got) {
            ("pass", Outcome::Pass) | ("fail", Outcome::Fail) => {}
            // Failing because no test matched is the runner's own verdict.
            ("none", Outcome::Unknown) => continue,
            ("none", Outcome::Fail) if failed => continue,
            (_, Outcome::Unknown) => unclear.push(command),
            _ => wrong.push(format!("{command}: {truth}, read as {got}")),
        }
        decidable += 1;
    }
    println!(
        "{} of {decidable} unclear:\n{}",
        unclear.len(),
        unclear.join("\n")
    );
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // Two in thirteen recordings discard the output or keep only its first
    // line, and two more keep little of it: those are unclear by construction.
    assert!(
        unclear.len() * 3 < decidable,
        "{} of {decidable}",
        unclear.len()
    );
}
