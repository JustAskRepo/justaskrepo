// Qdrant access. One collection for every repository; each point carries its
// repository, installation and job (the generation), and retrieval filters on
// the live generation (ADR-010 decision 4).

use qdrant_client::qdrant::{
    Condition, CreateCollectionBuilder, CreateFieldIndexCollectionBuilder, DeletePointsBuilder,
    Distance, FieldType, Filter, PointStruct, UpsertPointsBuilder, VectorParamsBuilder,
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
                Uuid::new_v4().to_string(),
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
