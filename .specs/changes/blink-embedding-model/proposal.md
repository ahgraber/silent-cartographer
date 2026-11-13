# Proposal: blink-embedding-model

> **Placeholder.**
> This proposal records the intent, stories, and scope of the change.
> The delta specs, `design.md`, and `tasks.md` are not written yet.
> Each open question below needs an explicit decision before the change is implemented.

## Intent

`search` and `similar` rank symbols by vectors from the bundled static embedding model `minishlab/potion-code-16M-v2`.
The Minish Lab has published `minishlab/blink-code-16M`, a static code model of 256 dimensions and 16M parameters, the same as the bundled model.
Its model card states that it supersedes `potion-code-16M-v2` and reports higher nDCG@10 scores than `potion-code-16M-v2` on three code benchmarks:

- CoIR: 46.82 against 40.67.
- RTEB(Code): 34.67 against 29.21.
- CodeEditSearch: 49.58 against 46.50, higher on all 13 languages, including Rust.

The card's benchmarks measure retrieval of whole documents and code changes.
No measurement shows which of the two models ranks the symbols that a c10r query needs higher.

This change measures both models on c10r's own queries and adopts `blink-code-16M` if it ranks better.

Model card: <https://huggingface.co/minishlab/blink-code-16M>, revision `787395537cf55f6768cd3c5c5c186739331f7ef6`, MIT License.

## User Stories

### Story: better-search-from-a-better-model

As an agent or developer, I want `search` and `similar` to use the embedding model that ranks the code I need highest, so that I find code by what it does in fewer queries.

> Ladders to north-star outcome 6 (**Find by intent**).

### Story: model-change-is-measured

As a c10r maintainer, I want a model change accepted only on a measured improvement in search accuracy, so that a model that scores well on general benchmarks does not make code search worse.

> Ladders to north-star outcome 6 (**Find by intent**) and to the principle **Calibration over coverage**.

## Scope

**In scope:**

- A comparison of `potion-code-16M-v2` and `blink-code-16M` on the search accuracy measurement that `search-accuracy` adds, on its frozen instances.
- If `blink-code-16M` ranks better: it becomes the bundled model, vendored at a fixed revision with its license and manifest.
- The store schema version is bumped, because a store embedded under a different model is refused before any vector is compared.
  Existing stores are rebuilt.
- The README model attribution and download size are updated.

**Out of scope:**

- Changes to how `search` combines its ranking signals.
- Models with a dimension other than 256, and models that are not static.
- More than one bundled model, or a setting that selects the model.
- Fine-tuning a model.

## Approach

- Depends on `search-accuracy`: its measurement is the acceptance gate.
- The model identity is already recorded with every build and is not named in any baseline spec, so the swap may need no requirement change.
  Delta specs are written only if a requirement changes, for example a chunk-size default.
- The chunk size is measured in tokens of the bundled model's tokenizer.
  `blink-code-16M` has its own uncased WordPiece vocabulary of 62,500 tokens, trained on code, so the default chunk size covers a different amount of source text.
- The `potion-code-16M-v2` tokenizer caps input at 512 tokens.
  The `blink-code-16M` configuration sets no cap (`max_length: null`).

## Open Questions

- Which accuracy gain justifies a swap, and on which languages it is measured.
- Whether the default chunk size of 512 tokens stays right under the new tokenizer, and whether the boundary probe runs again.
- Whether the uncased vocabulary splits identifiers such as `snake_case` and `camelCase` names worse than the bundled tokenizer does.
- Storage precision: the bundled model ships in float16 (~33 MB download); `blink-code-16M` ships in float32 (64 MB).
  A float16 conversion halves the size, but the comparison must then measure the converted vectors, not the published ones.
- The model was published on 2026-11-19 and its card changed on 2026-11-24.
  Which revision to pin, and whether to wait for the card to settle.
