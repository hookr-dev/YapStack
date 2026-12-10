# polish-eval

Scores the dictation polish rules (`crates/yapstack-polish`) against labelled dictations, and exports your own dictation history so you can label it. Everything runs locally. Nothing is sent anywhere.

## Score

```bash
cargo run -p polish-eval -- score tools/polish-eval/fixtures/standard.jsonl
cargo run -p polish-eval -- score ~/.yapstack-eval/dictations.jsonl --split dev --mismatches
```

`cargo test -p polish-eval` requires every row in `fixtures/*.jsonl` to match its label exactly with no false positives, so a fixture row records behaviour the rules already meet. Known gap, not yet a fixture: a repeated content phrase such as "I think I think we should wait." is kept as said.

Each line is `{"raw": "...", "expected": "...", "capability": "stutters", "split": "dev"}`. Only `raw` and `expected` are required. Words are compared after case folding and with edge punctuation stripped, so only word changes count.

For each capability the report gives:

- **fired**: raw words it changed, in labelled and unlabelled rows.
- **recall**: words it changed that the label also changes, over those plus the words the label changes that nothing did in rows naming that capability.
- **false positives**: words it changed that the label keeps, also as a share of all words the label keeps.

**Unchanged-word preservation** is the share of words the label keeps that come out unchanged. Any shortfall is collateral damage.

A word belongs to the first stage whose run changes it, with stages run as growing prefixes of the pipeline. So "I uh I think" credits "uh" to hesitations and the second "I" to stutters.

## Export and label your own dictations

```bash
cargo run -p polish-eval -- export
```

This opens the app's database read-only and writes `~/.yapstack-eval/dictations.jsonl`, outside the repository. Each row has the dictation id, a stable `dev` or `test` split, the raw recognizer text and `"expected": null`. Fill in `expected` with the text you want. Rows left `null` are not scored. Tune rules on `--split dev` and report `--split test`.

The export never replaces an existing file unless you pass `--force`, because the file may hold your labels. Never commit it. `.yapstack-eval/` is gitignored in case you export inside the repository with `--out`.
