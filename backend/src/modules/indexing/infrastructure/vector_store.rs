// Qdrant access. One collection for every repository; each point carries its
// repository, installation and job (the generation), and retrieval filters on
// the live generation (ADR-010 decision 4).

use qdrant_client::qdrant::{
    Condition, CreateCollectionBuilder, CreateFieldIndexCollectionBuilder, DeletePointsBuilder,
    Distance, FieldType, Filter, PointStruct, QueryPointsBuilder, ScoredPoint, UpsertPointsBuilder,
    VectorParamsBuilder,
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

pub(in crate::modules::indexing) async fn upsert(
    qdrant: &Qdrant,
    collection: &str,
    generation: &Generation,
    chunks: &[Chunk],
    vectors: Vec<Vec<f32>>,
) -> Result<(), AppError> {
    let points = chunks
        .iter()
        .zip(vectors)
        .map(|(chunk, vector)| {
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
            });
            let payload = Payload::try_from(payload).map_err(AppError::internal)?;
            Ok(PointStruct::new(
                point_id(generation.job_id, chunk).to_string(),
                vector,
                payload,
            ))
        })
        .collect::<Result<Vec<_>, AppError>>()?;

    qdrant
        .upsert_points(UpsertPointsBuilder::new(collection, points).wait(true))
        .await
        .map_err(unavailable)?;
    Ok(())
}

/// Deletes every generation of a repository except `keep` — not only the one
/// before it, so cleanup a previous job failed to finish is retried here.
pub(in crate::modules::indexing) async fn delete_other_generations(
    qdrant: &Qdrant,
    collection: &str,
    repository_id: RepositoryId,
    keep: IndexJobId,
) -> Result<(), AppError> {
    let filter = Filter {
        must: vec![Condition::matches("repository_id", repository_id.0)],
        must_not: vec![Condition::matches("job_id", keep.to_string())],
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
