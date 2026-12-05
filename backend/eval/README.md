# Retrieval evaluation

Whether a change to retrieval helps is decided here, not by feel. Hybrid keyword search
(plan 5.1) and rewriting follow-up questions (5.3) are kept only if they beat the
recorded baseline on a set large enough to show a difference.

## What is in here

- `retrieval/<repo>.json` — a labelled question set for one indexed repository. Each
  question names the line ranges that answer it, in the commit it was labelled against.
- `results/<repo>-<label>.json` — a recorded run: every question's search text, what came
  back, and the scores.
- `../examples/retrieval_eval.rs` — the runner. It asks `chat` for the search text and
  `indexing` for the matches through their public APIs, the same path an answer takes.

## Running it

It needs the local stack and the repository indexed at the labelled commit (it warns when
the live index is at another commit). It reads the server's environment, so pass the same
local overrides:

```bash
DATABASE_URL=postgres://justaskrepo:justaskrepo@localhost:5433/justaskrepo \
VALKEY_URL=redis://localhost:6380 QDRANT_URL=http://localhost:6334 QDRANT_API_KEY=local-dev-key \
cargo run --example retrieval_eval -- eval/retrieval/newsaiagent.json \
  --label hybrid --baseline eval/results/newsaiagent-dense-k8.json
```

`--k` is how many chunks are retrieved (8, as `CHAT_MAX_SOURCES`); `--out` records the run.
One embedding call per question. Runs are deterministic, so any difference is real.

## The scores

A retrieved chunk is relevant when it overlaps a labelled range, so a set keeps working
when chunking changes. Per question: the rank of the first relevant chunk, and recall at 3
and at k (the share of labelled ranges found). Summaries are by question kind:

- `concept` — plain language that names nothing in the code. Dense search's job.
- `identifier` — names a function, type, constant or file. Where keyword search should help.
- `follow_up` — means little alone; carries `earlier_questions`. Where rewriting should help.

## Labelling a new set

Read the indexed code first (the chunk payloads in Qdrant, or the commit on GitHub), write
questions a user would ask, and label the smallest ranges that answer each one. When two
places each answer the question on their own, word the question so one does; recall
counts every range as needed. Record `repository_id` and the commit.

## What the baseline says (2026-12-05)

`newsaiagent` (19 chunks, 23 questions, dense, k = 8): MRR 0.899, hit@1 0.826, recall@3
0.978. Every identifier question finds its answer first, and recall is near 1 for every
kind, because eight results are over 40% of the repository. **This set cannot show a gain from
hybrid search.** Follow-ups rank lower (MRR 0.767 over 5 questions), which is the only
headroom, and too few questions to act on. A decision on 5.1 or 5.3 needs a set on a
repository of thousands of chunks.
