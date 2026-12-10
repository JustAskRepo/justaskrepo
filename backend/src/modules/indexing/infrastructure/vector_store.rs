// Qdrant access. One collection for every repository; each point carries its
// repository, installation and job (the generation), and retrieval filters on
// the live generation (ADR-010 decision 4).

use std::collections::HashMap;

use qdrant_client::qdrant::{
    Condition, CreateCollectionBuilder, CreateFieldIndexCollectionBuilder, DeletePointsBuilder,
    DenseVector, Distance, FieldType, Filter, PayloadIncludeSelector, PointId, PointStruct,
    QueryPointsBuilder, RetrievedPoint, ScoredPoint, ScrollPointsBuilder, UpsertPointsBuilder,
    VectorParamsBuilder, vector_output::Vector, vectors_output::VectorsOptions,
    with_payload_selector::SelectorOptions,
};
use qdrant_client::{Payload, Qdrant};
use serde_json::json;
use uuid::Uuid;

use crate::modules::indexing::domain::chunk::Chunk;
use crate::shared_kernel::{
    error::AppError,
    types::{IndexJobId, InstallationId, RepositoryId},
};

fn unavailable(error: impl std::fmt::Display) -> AppError {
    tracing::warn!(%error, "qdrant request failed");
    AppError::Unavailable { service: "qdrant" }
}

/// Creates the collection and its payload indexes if they are missing. Safe
/// to call on every start; a second caller racing the first is harmless.
pub(in crate::modules::indexing) async fn ensure_collection(
    qdrant: &Qdrant,
    collection: &str,
    dimensions: u64,
) -> Result<(), AppError> {
    if qdrant
        .collection_exists(collection)
        .await
        .map_err(unavailable)?
    {
        return Ok(());
    }

    qdrant
        .create_collection(
            CreateCollectionBuilder::new(collection)
                .vectors_config(VectorParamsBuilder::new(dimensions, Distance::Cosine)),
        )
        .await
        .map_err(unavailable)?;

    for (field, kind) in [
        ("repository_id", FieldType::Integer),
        ("installation_id", FieldType::Integer),
        ("job_id", FieldType::Keyword),
    ] {
        qdrant
            .create_field_index(
                CreateFieldIndexCollectionBuilder::new(collection, field, kind).wait(true),
            )
            .await
            .map_err(unavailable)?;
    }

    tracing::info!(collection, dimensions, "created vector collection");
    Ok(())
}

/// Namespaces this crate's point ids. Any fixed UUID would do; it must never
/// change, or re-runs would stop matching the points they meant to replace.
const POINT_NAMESPACE: Uuid = Uuid::from_u128(0x0744_4c32_9299_4629_9a65_c8f8_e0fe_8a9b);

/// A chunk's point id within its generation. Deterministic, so a write that
/// repeats — a retried batch, or a straggler from an attempt that lost its
/// lease — replaces the point instead of adding a duplicate. Spans within a
/// file never overlap, so path and lines identify a chunk.
fn point_id(job_id: IndexJobId, chunk: &Chunk) -> Uuid {
    let name = format!(
        "{job_id}:{}:{}:{}",
        chunk.path, chunk.start_line, chunk.end_line
    );
    Uuid::new_v5(&POINT_NAMESPACE, name.as_bytes())
}

pub(in crate::modules::indexing) struct Generation {
    pub(in crate::modules::indexing) job_id: IndexJobId,
    pub(in crate::modules::indexing) repository_id: RepositoryId,
    pub(in crate::modules::indexing) installation_id: InstallationId,
    pub(in crate::modules::indexing) commit_sha: String,
}

/// A chunk ready to store: its vector, and the hash that vector was made from.
pub(in crate::modules::indexing) struct Embedded<'a> {
    pub(in crate::modules::indexing) chunk: &'a Chunk,
    pub(in crate::modules::indexing) content_hash: &'a str,
    pub(in crate::modules::indexing) vector: Vec<f32>,
}

pub(in crate::modules::indexing) async fn upsert(
    qdrant: &Qdrant,
    collection: &str,
    generation: &Generation,
    embedded: Vec<Embedded<'_>>,
) -> Result<(), AppError> {
    let points = embedded
        .into_iter()
        .map(
            |Embedded {
                 chunk,
                 content_hash,
                 vector,
             }| {
                let payload = json!({
                    "repository_id": generation.repository_id.0,
                    "installation_id": generation.installation_id.0,
                    "job_id": generation.job_id.to_string(),
                    "commit_sha": generation.commit_sha,
                    "path": chunk.path,
                    "language": chunk.language,
                    "start_line": chunk.start_line,
                    "end_line": chunk.end_line,
                    "text": chunk.text,
                    "content_hash": content_hash,
                });
                let payload = Payload::try_from(payload).map_err(AppError::internal)?;
                Ok(PointStruct::new(
                    point_id(generation.job_id, chunk).to_string(),
                    vector,
                    payload,
                ))
            },
        )
        .collect::<Result<Vec<_>, AppError>>()?;

    qdrant
        .upsert_points(UpsertPointsBuilder::new(collection, points).wait(true))
        .await
        .map_err(unavailable)?;
    Ok(())
}

/// Points per scroll request when reading a generation back.
const SCROLL_PAGE: u32 = 512;

/// One generation's vectors, by the content hash each was made from, so a new
/// generation can copy the ones whose chunk has not changed. A point stored
/// without a hash, by a job that predates them, is left out and its chunk
/// embedded again.
pub(in crate::modules::indexing) async fn vectors_by_hash(
    qdrant: &Qdrant,
    collection: &str,
    job_id: IndexJobId,
) -> Result<HashMap<String, Vec<f32>>, AppError> {
    let mut vectors = HashMap::new();
    let mut offset: Option<PointId> = None;
    loop {
        let mut request = ScrollPointsBuilder::new(collection)
            .filter(Filter::must([Condition::matches(
                "job_id",
                job_id.to_string(),
            )]))
            .limit(SCROLL_PAGE)
            .with_payload(SelectorOptions::Include(PayloadIncludeSelector {
                fields: vec!["content_hash".to_owned()],
            }))
            .with_vectors(true);
        if let Some(offset) = offset.take() {
            request = request.offset(offset);
        }
        let page = qdrant.scroll(request).await.map_err(unavailable)?;
        vectors.extend(page.result.into_iter().filter_map(hashed_vector));
        match page.next_page_offset {
            Some(next) => offset = Some(next),
            None => return Ok(vectors),
        }
    }
}

fn hashed_vector(point: RetrievedPoint) -> Option<(String, Vec<f32>)> {
    let hash = point.payload.get("content_hash")?.as_str()?.clone();
    match point.vectors?.vectors_options? {
        VectorsOptions::Vector(output) => match output.into_vector() {
            Vector::Dense(DenseVector { data }) => Some((hash, data)),
            _ => None,
        },
        VectorsOptions::Vectors(_) => None,
    }
}

/// Deletes every generation of a repository except those in `keep` — not only
/// the one before, so cleanup a previous job failed to finish is retried here.
pub(in crate::modules::indexing) async fn delete_other_generations(
    qdrant: &Qdrant,
    collection: &str,
    repository_id: RepositoryId,
    keep: &[IndexJobId],
) -> Result<(), AppError> {
    let filter = Filter {
        must: vec![Condition::matches("repository_id", repository_id.0)],
        must_not: keep
            .iter()
            .map(|job| Condition::matches("job_id", job.to_string()))
            .collect(),
        ..Default::default()
    };
    delete(qdrant, collection, filter).await
}

/// Removes what a failed or cancelled job wrote. Invisible to retrieval either
/// way; this only reclaims the space.
pub(in crate::modules::indexing) async fn delete_generation(
    qdrant: &Qdrant,
    collection: &str,
    job_id: IndexJobId,
) -> Result<(), AppError> {
    delete(
        qdrant,
        collection,
        Filter::must([Condition::matches("job_id", job_id.to_string())]),
    )
    .await
}

pub(in crate::modules::indexing) async fn delete_installation(
    qdrant: &Qdrant,
    collection: &str,
    installation_id: InstallationId,
) -> Result<(), AppError> {
    delete(
        qdrant,
        collection,
        Filter::must([Condition::matches("installation_id", installation_id.0)]),
    )
    .await
}

pub(in crate::modules::indexing) async fn delete_repository(
    qdrant: &Qdrant,
    collection: &str,
    repository_id: RepositoryId,
    installation_id: InstallationId,
) -> Result<(), AppError> {
    delete(
        qdrant,
        collection,
        Filter::must([
            Condition::matches("repository_id", repository_id.0),
            Condition::matches("installation_id", installation_id.0),
        ]),
    )
    .await
}

pub(in crate::modules::indexing) struct CodeMatch {
    pub(in crate::modules::indexing) repository_id: RepositoryId,
    pub(in crate::modules::indexing) commit_sha: String,
    pub(in crate::modules::indexing) path: String,
    pub(in crate::modules::indexing) language: String,
    pub(in crate::modules::indexing) start_line: u32,
    pub(in crate::modules::indexing) end_line: u32,
    pub(in crate::modules::indexing) text: String,
    pub(in crate::modules::indexing) score: f32,
}

/// Nearest chunks across several repositories, each restricted to its live
/// generation. A repository's points from any other job are invisible here.
pub(in crate::modules::indexing) async fn search(
    qdrant: &Qdrant,
    collection: &str,
    vector: Vec<f32>,
    generations: &[(RepositoryId, IndexJobId)],
    limit: u64,
) -> Result<Vec<CodeMatch>, AppError> {
    let live = generations.iter().map(|(repository_id, job_id)| {
        Condition::from(Filter::must([
            Condition::matches("repository_id", repository_id.0),
            Condition::matches("job_id", job_id.to_string()),
        ]))
    });

    let found = qdrant
        .query(
            QueryPointsBuilder::new(collection)
                .query(vector)
                .filter(Filter::should(live))
                .limit(limit)
                .with_payload(true),
        )
        .await
        .map_err(unavailable)?;

    Ok(found.result.into_iter().filter_map(code_match).collect())
}

/// `None` for a point missing the fields every upsert writes — a point some
/// other writer put in the collection, which is skipped rather than failing
/// the search.
fn code_match(point: ScoredPoint) -> Option<CodeMatch> {
    let text = |key: &str| point.try_get(key)?.as_str().cloned();
    let line = |key: &str| u32::try_from(point.try_get(key)?.as_integer()?).ok();
    Some(CodeMatch {
        repository_id: RepositoryId(point.try_get("repository_id")?.as_integer()?),
        commit_sha: text("commit_sha")?,
        path: text("path")?,
        language: text("language")?,
        start_line: line("start_line")?,
        end_line: line("end_line")?,
        text: text("text")?,
        score: point.score,
    })
}

async fn delete(qdrant: &Qdrant, collection: &str, filter: Filter) -> Result<(), AppError> {
    qdrant
        .delete_points(
            DeletePointsBuilder::new(collection)
                .points(filter)
                .wait(true),
        )
        .await
        .map_err(unavailable)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(path: &str, start_line: usize, end_line: usize) -> Chunk {
        Chunk {
            path: path.to_owned(),
            language: "rust",
            start_line,
            end_line,
            text: String::new(),
        }
    }

    #[test]
    fn a_chunk_gets_the_same_point_id_every_time_it_is_written() {
        let job = IndexJobId(Uuid::new_v4());
        assert_eq!(
            point_id(job, &chunk("src/a.rs", 1, 9)),
            point_id(job, &chunk("src/a.rs", 1, 9))
        );
    }

    /// A collection of its own on the local server from docker-compose.dev.yml.
    async fn scratch_collection() -> Result<(Qdrant, String), AppError> {
        let qdrant = Qdrant::from_url("http://localhost:6334")
            .api_key("local-dev-key")
            .build()
            .map_err(AppError::internal)?;
        let collection = format!("justaskrepo_test_{}", Uuid::new_v4().simple());
        ensure_collection(&qdrant, &collection, 4).await?;
        Ok((qdrant, collection))
    }

    fn cosine(a: &[f32], b: &[f32]) -> f32 {
        let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
        let norm = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
        dot / (norm(a) * norm(b))
    }

    #[tokio::test]
    #[ignore = "needs Qdrant from docker-compose.dev.yml"]
    async fn a_generation_reads_back_by_content_hash_across_pages() -> Result<(), AppError> {
        let (qdrant, collection) = scratch_collection().await?;
        let generation = |job_id| Generation {
            job_id,
            repository_id: RepositoryId(1),
            installation_id: InstallationId(1),
            commit_sha: "abc".to_owned(),
        };
        let (live, other) = (IndexJobId(Uuid::new_v4()), IndexJobId(Uuid::new_v4()));
        let lines = 1..=(SCROLL_PAGE as usize + 88);
        let chunks: Vec<Chunk> = lines.clone().map(|n| chunk("src/a.rs", n, n)).collect();
        let hashes: Vec<String> = lines.map(|n| format!("hash-{n}")).collect();
        let vector = |n: usize| vec![n as f32, 1.0, 0.0, 0.0];

        let written = chunks
            .iter()
            .zip(&hashes)
            .map(|(chunk, hash)| Embedded {
                chunk,
                content_hash: hash,
                vector: vector(chunk.start_line),
            })
            .collect();
        upsert(&qdrant, &collection, &generation(live), written).await?;
        let stray = Embedded {
            chunk: &chunks[0],
            content_hash: "elsewhere",
            vector: vector(0),
        };
        upsert(&qdrant, &collection, &generation(other), vec![stray]).await?;

        let found = vectors_by_hash(&qdrant, &collection, live).await;
        qdrant
            .delete_collection(&collection)
            .await
            .map_err(AppError::internal)?;
        let found = found?;

        assert_eq!(found.len(), chunks.len());
        assert!(!found.contains_key("elsewhere"));
        // Cosine collections store vectors normalised: the direction survives.
        let seventh = found.get("hash-7").map(|v| cosine(v, &vector(7)));
        assert!(seventh.is_some_and(|c| c > 0.999_99), "{seventh:?}");
        Ok(())
    }

    #[tokio::test]
    #[ignore = "needs Qdrant from docker-compose.dev.yml"]
    async fn cleanup_keeps_every_generation_it_is_told_to() -> Result<(), AppError> {
        let (qdrant, collection) = scratch_collection().await?;
        let jobs: Vec<IndexJobId> = (0..3).map(|_| IndexJobId(Uuid::new_v4())).collect();
        let only = chunk("src/a.rs", 1, 1);
        for job_id in &jobs {
            let generation = Generation {
                job_id: *job_id,
                repository_id: RepositoryId(1),
                installation_id: InstallationId(1),
                commit_sha: "abc".to_owned(),
            };
            let point = Embedded {
                chunk: &only,
                content_hash: "h",
                vector: vec![1.0, 0.0, 0.0, 0.0],
            };
            upsert(&qdrant, &collection, &generation, vec![point]).await?;
        }

        let kept = &jobs[..2];
        let cleaned = delete_other_generations(&qdrant, &collection, RepositoryId(1), kept).await;
        let mut left = Vec::new();
        for job_id in &jobs {
            left.push(
                vectors_by_hash(&qdrant, &collection, *job_id)
                    .await
                    .map(|v| v.len()),
            );
        }
        qdrant
            .delete_collection(&collection)
            .await
            .map_err(AppError::internal)?;
        cleaned?;
        let left: Vec<usize> = left.into_iter().collect::<Result<_, _>>()?;

        assert_eq!(left, vec![1, 1, 0]);
        Ok(())
    }

    #[test]
    fn point_ids_differ_by_generation_path_and_span() {
        let job = IndexJobId(Uuid::new_v4());
        let id = point_id(job, &chunk("src/a.rs", 1, 9));
        assert_ne!(
            id,
            point_id(IndexJobId(Uuid::new_v4()), &chunk("src/a.rs", 1, 9))
        );
        assert_ne!(id, point_id(job, &chunk("src/b.rs", 1, 9)));
        assert_ne!(id, point_id(job, &chunk("src/a.rs", 1, 10)));
    }
}
