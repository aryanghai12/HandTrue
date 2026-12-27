# Tokenizer calibration fixtures

Ten texts that earlier versions of Velra put into real sessions, byte for byte,
and in `measured.json` what each one cost. The counts were measured: two
otherwise identical sessions, one with the text, and the difference in billed
input tokens. Repeating one prompt gave a difference of 0, and two copies of a
text cost exactly twice one copy.

`text::estimate_tokens` must stay at or above every one of them
(`crates/velra-core/tests/token_estimate.rs`). Two are dense with paths and
eight open with prose, and that matters: an estimate fitted to the first kind
read up to 7.9% below the cost of the second.
