// Scores retrieval against a labelled question set (eval/retrieval/*.json).
//
// Each question is turned into search text by chat and searched by indexing,
// through their public APIs, exactly as an answer would be. A retrieved chunk
// counts as relevant when it overlaps a labelled line range, so a set keeps
// working when chunking changes.
//
//   cargo run --example retrieval_eval -- eval/retrieval/newsaiagent.json \
//       [--k 8] [--label dense] [--out eval/results/x.json] [--baseline eval/results/y.json]
//
// It reads the same environment as the server, so run it with the same local
// overrides (see eval/README.md). It costs one embedding call per question.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};

use justaskrepo::infrastructure::{AppContext, config::AppConfig};
use justaskrepo::modules::chat::{GetSearchTextQuery, handle_get_search_text};
use justaskrepo::modules::indexing::{
    GetIndexStatusQuery, SearchCodeQuery, handle_get_index_status, handle_search_code,
};
use justaskrepo::shared_kernel::types::RepositoryId;

#[derive(Deserialize)]
struct QuestionSet {
    repository: String,
    /// GitHub's id for the repository; `null` until the App can see it.
    repository_id: Option<i64>,
    commit: String,
    questions: Vec<Question>,
}

#[derive(Deserialize)]
struct Question {
    id: String,
    kind: String,
    question: String,
    #[serde(default)]
    earlier_questions: Vec<String>,
    relevant: Vec<Target>,
}

#[derive(Deserialize, Serialize, Clone)]
struct Target {
    path: String,
    lines: [u32; 2],
}

#[derive(Serialize, Deserialize, Clone)]
struct Retrieved {
    path: String,
    start_line: u32,
    end_line: u32,
}

#[derive(Serialize, Deserialize, Clone, Copy, Default, PartialEq, Debug)]
struct Scores {
    /// 1-based rank of the first relevant chunk; `None` when none was in the top k.
    first_relevant: Option<usize>,
    reciprocal_rank: f64,
    recall_at_3: f64,
    recall_at_k: f64,
}

#[derive(Serialize, Deserialize)]
struct QuestionResult {
    id: String,
    kind: String,
    search_text: String,
    scores: Scores,
    retrieved: Vec<Retrieved>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Default, Debug)]
struct Summary {
    questions: usize,
    mrr: f64,
    hit_at_1: f64,
    recall_at_3: f64,
    recall_at_k: f64,
}

#[derive(Serialize, Deserialize)]
struct Run {
    label: String,
    set: String,
    repository: String,
    labelled_commit: String,
    indexed_commit: Option<String>,
    k: usize,
    summary: BTreeMap<String, Summary>,
    results: Vec<QuestionResult>,
}

struct Args {
    set: PathBuf,
    k: usize,
    label: String,
    out: Option<PathBuf>,
    baseline: Option<PathBuf>,
}

fn parse_args() -> anyhow::Result<Args> {
    let mut args = std::env::args().skip(1);
    let mut set = None;
    let (mut k, mut label, mut out, mut baseline) = (8, "dense".to_owned(), None, None);
    while let Some(arg) = args.next() {
        let mut value = || args.next().with_context(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--k" => k = value()?.parse().context("--k is a number")?,
            "--label" => label = value()?,
            "--out" => out = Some(PathBuf::from(value()?)),
            "--baseline" => baseline = Some(PathBuf::from(value()?)),
            _ if set.is_none() => set = Some(PathBuf::from(&arg)),
            _ => bail!("unexpected argument {arg}"),
        }
    }
    Ok(Args {
        set: set.context("usage: retrieval_eval <set.json> [--k 8] [--label name] [--out file] [--baseline file]")?,
        k,
        label,
        out,
        baseline,
    })
}

fn overlaps(chunk: &Retrieved, target: &Target) -> bool {
    chunk.path == target.path
        && chunk.start_line <= target.lines[1]
        && target.lines[0] <= chunk.end_line
}

fn score(retrieved: &[Retrieved], relevant: &[Target]) -> Scores {
    let first_relevant = retrieved
        .iter()
        .position(|chunk| relevant.iter().any(|t| overlaps(chunk, t)))
        .map(|i| i + 1);
    let recall = |top: usize| {
        if relevant.is_empty() {
            return 0.0;
        }
        let window = &retrieved[..top.min(retrieved.len())];
        let found = relevant
            .iter()
            .filter(|t| window.iter().any(|chunk| overlaps(chunk, t)))
            .count();
        found as f64 / relevant.len() as f64
    };
    Scores {
        first_relevant,
        reciprocal_rank: first_relevant.map_or(0.0, |rank| 1.0 / rank as f64),
        recall_at_3: recall(3),
        recall_at_k: recall(retrieved.len()),
    }
}

fn summarise<'a>(scores: impl Iterator<Item = &'a Scores>) -> Summary {
    let all: Vec<&Scores> = scores.collect();
    let n = all.len();
    if n == 0 {
        return Summary::default();
    }
    let mean = |f: fn(&Scores) -> f64| all.iter().map(|s| f(s)).sum::<f64>() / n as f64;
    Summary {
        questions: n,
        mrr: mean(|s| s.reciprocal_rank),
        hit_at_1: mean(|s| f64::from(u8::from(s.first_relevant == Some(1)))),
        recall_at_3: mean(|s| s.recall_at_3),
        recall_at_k: mean(|s| s.recall_at_k),
    }
}

fn summaries(results: &[QuestionResult]) -> BTreeMap<String, Summary> {
    let mut by_kind: BTreeMap<String, Summary> = BTreeMap::new();
    by_kind.insert(
        "all".to_owned(),
        summarise(results.iter().map(|r| &r.scores)),
    );
    let mut kinds: Vec<&str> = results.iter().map(|r| r.kind.as_str()).collect();
    kinds.sort_unstable();
    kinds.dedup();
    for kind in kinds {
        let scores = results.iter().filter(|r| r.kind == kind).map(|r| &r.scores);
        by_kind.insert(kind.to_owned(), summarise(scores));
    }
    by_kind
}

fn rank(scores: &Scores) -> String {
    scores
        .first_relevant
        .map_or_else(|| "miss".to_owned(), |r| r.to_string())
}

fn print_run(run: &Run) {
    println!(
        "{} — {} questions, top {}, \"{}\"",
        run.repository,
        run.results.len(),
        run.k,
        run.label
    );
    println!(
        "{:<24} {:<10} {:>5} {:>6} {:>6}",
        "question", "kind", "rank", "R@3", "R@k"
    );
    for r in &run.results {
        println!(
            "{:<24} {:<10} {:>5} {:>6.2} {:>6.2}",
            r.id,
            r.kind,
            rank(&r.scores),
            r.scores.recall_at_3,
            r.scores.recall_at_k
        );
    }
    println!();
    println!(
        "{:<12} {:>4} {:>6} {:>6} {:>6} {:>6}",
        "", "n", "MRR", "hit@1", "R@3", "R@k"
    );
    for (kind, s) in &run.summary {
        println!(
            "{:<12} {:>4} {:>6.3} {:>6.3} {:>6.3} {:>6.3}",
            kind, s.questions, s.mrr, s.hit_at_1, s.recall_at_3, s.recall_at_k
        );
    }
}

fn print_comparison(run: &Run, baseline: &Run) {
    println!();
    println!("against \"{}\":", baseline.label);
    for (kind, now) in &run.summary {
        let Some(then) = baseline.summary.get(kind) else {
            continue;
        };
        println!(
            "{:<12} MRR {:+.3}  hit@1 {:+.3}  R@3 {:+.3}  R@k {:+.3}",
            kind,
            now.mrr - then.mrr,
            now.hit_at_1 - then.hit_at_1,
            now.recall_at_3 - then.recall_at_3,
            now.recall_at_k - then.recall_at_k
        );
    }
    let before: BTreeMap<&str, &Scores> = baseline
        .results
        .iter()
        .map(|r| (r.id.as_str(), &r.scores))
        .collect();
    for r in &run.results {
        if let Some(then) = before.get(r.id.as_str())
            && then.first_relevant != r.scores.first_relevant
        {
            println!("  {:<24} rank {} -> {}", r.id, rank(then), rank(&r.scores));
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = parse_args()?;
    let set: QuestionSet = serde_json::from_str(
        &std::fs::read_to_string(&args.set)
            .with_context(|| format!("reading {}", args.set.display()))?,
    )
    .context("parsing the question set")?;

    dotenvy::dotenv().ok();
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let ctx = AppContext::new(&AppConfig::from_env()?).await?;
    let repository_id = RepositoryId(set.repository_id.with_context(|| {
        format!(
            "{} has no repository_id yet: install the App on it and fill it in",
            set.repository
        )
    })?);

    let status = handle_get_index_status(GetIndexStatusQuery { repository_id }, &ctx).await?;
    let indexed_commit = status.last_indexed_commit_sha;
    match indexed_commit.as_deref() {
        None => bail!("{} has no live index; index it first", set.repository),
        Some(sha) if sha != set.commit => eprintln!(
            "warning: {} is indexed at {sha}, but the labels are for {}; line ranges may be off",
            set.repository, set.commit
        ),
        Some(_) => {}
    }

    let mut results = Vec::with_capacity(set.questions.len());
    for q in set.questions {
        let search_text = handle_get_search_text(
            GetSearchTextQuery {
                question: q.question.clone(),
                earlier_questions: q.earlier_questions.clone(),
            },
            &ctx,
        )
        .await?
        .text;
        let found = handle_search_code(
            SearchCodeQuery {
                repository_ids: vec![repository_id],
                text: search_text.clone(),
                limit: args.k,
            },
            &ctx,
        )
        .await
        .with_context(|| format!("searching for {}", q.id))?;
        let retrieved: Vec<Retrieved> = found
            .matches
            .into_iter()
            .map(|m| Retrieved {
                path: m.path,
                start_line: m.start_line,
                end_line: m.end_line,
            })
            .collect();
        results.push(QuestionResult {
            scores: score(&retrieved, &q.relevant),
            id: q.id,
            kind: q.kind,
            search_text,
            retrieved,
        });
    }

    let run = Run {
        label: args.label,
        set: args.set.display().to_string(),
        repository: set.repository,
        labelled_commit: set.commit,
        indexed_commit,
        k: args.k,
        summary: summaries(&results),
        results,
    };
    print_run(&run);

    if let Some(path) = &args.baseline {
        let baseline: Run = serde_json::from_str(
            &std::fs::read_to_string(path)
                .with_context(|| format!("reading {}", path.display()))?,
        )?;
        print_comparison(&run, &baseline);
    }
    if let Some(path) = &args.out {
        std::fs::write(path, serde_json::to_string_pretty(&run)? + "\n")
            .with_context(|| format!("writing {}", path.display()))?;
        println!("\nwrote {}", path.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(path: &str, start_line: u32, end_line: u32) -> Retrieved {
        Retrieved {
            path: path.to_owned(),
            start_line,
            end_line,
        }
    }

    fn target(path: &str, a: u32, b: u32) -> Target {
        Target {
            path: path.to_owned(),
            lines: [a, b],
        }
    }

    #[test]
    fn a_chunk_is_relevant_when_it_overlaps_a_labelled_range_in_the_same_file() {
        let t = target("a.py", 10, 20);
        assert!(overlaps(&chunk("a.py", 1, 10), &t));
        assert!(overlaps(&chunk("a.py", 20, 40), &t));
        assert!(!overlaps(&chunk("a.py", 21, 40), &t));
        assert!(!overlaps(&chunk("b.py", 10, 20), &t));
    }

    #[test]
    fn rank_and_recall_follow_the_order_retrieved() {
        let retrieved = [
            chunk("x.py", 1, 5),
            chunk("a.py", 1, 30),
            chunk("y.py", 1, 5),
            chunk("b.py", 1, 9),
        ];
        let relevant = [target("a.py", 10, 20), target("b.py", 5, 5)];
        let s = score(&retrieved, &relevant);
        assert_eq!(s.first_relevant, Some(2));
        assert!((s.reciprocal_rank - 0.5).abs() < 1e-9);
        assert!((s.recall_at_3 - 0.5).abs() < 1e-9);
        assert!((s.recall_at_k - 1.0).abs() < 1e-9);
    }

    #[test]
    fn nothing_relevant_retrieved_scores_zero() {
        let s = score(&[chunk("x.py", 1, 5)], &[target("a.py", 1, 5)]);
        assert_eq!(s, Scores::default());
    }
}
