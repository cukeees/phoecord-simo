# sigdiff.py

Re-finds a Phoenix build's `signatures/phoenix.toml` entries in the next build (task 2.4.21).

    python -I sigdiff.py OLD_EXE NEW_EXE signatures/phoenix.toml 0.1.0.2208 --out out.json [--only a,b]

Per entry: `unchanged` (unique as is), `matched` / `ambiguous` (best candidates with scores; the pattern is
written from NEW_EXE's own bytes, masked and unique), or `unmatched` (needs hand work: strings, callers, a live
probe). Scores are difflib ratios over instruction shapes. Methods: same-prologue candidates ranked by shape,
the entry's own site mapped into the best candidate by stream alignment. Twin copies (generic monomorphs)
score alike and are `ambiguous`: tell them apart by strings (`Bin.strings_of`), callers or a vtable.
Needs python 3 with capstone, pefile, numpy. Works on one 300 MB exe in a few minutes; run per area with `--only`.
