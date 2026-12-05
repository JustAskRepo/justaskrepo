// The GitHub webhook route end to end: a signed delivery in, rows changed (or
// not) in Postgres. Needs the local stack; see tests/support/mod.rs.

mod support;

use std::time::Duration;

use support::{read, seed, start, unique_id};

fn push(repository_id: i64, git_ref: &str, before: &str, after: &str) -> String {
    serde_json::json!({
        "ref": git_ref,
        "before": before,
        "after": after,
        "deleted": false,
        "repository": { "id": repository_id, "default_branch": "main" },
    })
    .to_string()
}

// GitHub's documented example, so a passing test means the route checks
// signatures the way GitHub makes them, not merely the way this file does.
#[test]
fn the_test_signer_matches_githubs_published_example() {
    assert_eq!(
        support::sign_with("It's a Secret to Everybody", b"Hello, World!"),
        "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17"
    );
}

#[tokio::test]
#[ignore = "needs the local stack (docker-compose.dev.yml)"]
async fn a_push_to_the_indexed_branch_records_the_new_head() {
    let stack = start().await;
    let repo = unique_id();
    seed::live_index(stack.db(), repo, unique_id(), "tester/app", "aaaa").await;

    let res = stack
        .webhook("push", &push(repo, "refs/heads/main", "aaaa", "bbbb"))
        .await;

    assert_eq!(res.status(), 204);
    assert_eq!(
        read::head_sha(stack.db(), repo).await.as_deref(),
        Some("bbbb")
    );
    assert!(read::head_verified(stack.db(), repo).await);
}

#[tokio::test]
#[ignore = "needs the local stack (docker-compose.dev.yml)"]
async fn a_push_that_skips_the_stored_head_is_left_for_the_sweep_to_verify() {
    let stack = start().await;
    let repo = unique_id();
    seed::live_index(stack.db(), repo, unique_id(), "tester/app", "aaaa").await;

    // Starts from a commit we never saw: a delivery was lost, or this one is late.
    let res = stack
        .webhook("push", &push(repo, "refs/heads/main", "eeee", "ffff"))
        .await;

    assert_eq!(res.status(), 204);
    assert_eq!(
        read::head_sha(stack.db(), repo).await.as_deref(),
        Some("ffff")
    );
    assert!(!read::head_verified(stack.db(), repo).await);
}

#[tokio::test]
#[ignore = "needs the local stack (docker-compose.dev.yml)"]
async fn a_redelivered_push_is_acknowledged_and_skipped() {
    let stack = start().await;
    let repo = unique_id();
    seed::live_index(stack.db(), repo, unique_id(), "tester/app", "aaaa").await;
    let delivery = uuid::Uuid::new_v4().to_string();
    let body = push(repo, "refs/heads/main", "aaaa", "bbbb");

    assert_eq!(
        stack
            .webhook_with_id("push", &body, &delivery)
            .await
            .status(),
        204
    );
    assert_eq!(
        stack
            .webhook_with_id("push", &body, &delivery)
            .await
            .status(),
        202
    );
    assert_eq!(
        read::head_sha(stack.db(), repo).await.as_deref(),
        Some("bbbb")
    );
}

#[tokio::test]
#[ignore = "needs the local stack (docker-compose.dev.yml)"]
async fn a_push_to_another_branch_changes_nothing() {
    let stack = start().await;
    let repo = unique_id();
    seed::live_index(stack.db(), repo, unique_id(), "tester/app", "aaaa").await;

    let res = stack
        .webhook("push", &push(repo, "refs/heads/feature", "aaaa", "cccc"))
        .await;

    assert_eq!(res.status(), 202);
    assert_eq!(
        read::head_sha(stack.db(), repo).await.as_deref(),
        Some("aaaa")
    );
}

#[tokio::test]
#[ignore = "needs the local stack (docker-compose.dev.yml)"]
async fn an_unsigned_or_forged_delivery_is_refused_and_changes_nothing() {
    let stack = start().await;
    let repo = unique_id();
    seed::live_index(stack.db(), repo, unique_id(), "tester/app", "aaaa").await;
    let body = push(repo, "refs/heads/main", "aaaa", "dddd");

    let unsigned = stack.deliver("push", &body, None).await;
    let forged = stack
        .deliver("push", &body, Some(format!("sha256={}", "0".repeat(64))))
        .await;

    assert_eq!(unsigned.status(), 401);
    assert_eq!(forged.status(), 401);
    assert_eq!(
        read::head_sha(stack.db(), repo).await.as_deref(),
        Some("aaaa")
    );
}

#[tokio::test]
#[ignore = "needs the local stack (docker-compose.dev.yml)"]
async fn uninstalling_purges_the_index_and_the_conversations_read_through_it() {
    let stack = start().await;
    let _listeners = [
        justaskrepo::modules::auth::subscribe(&stack.ctx).await,
        justaskrepo::modules::chat::subscribe(&stack.ctx).await,
        justaskrepo::modules::indexing::subscribe(&stack.ctx).await,
    ];
    let db = stack.db();
    let user = seed::user(db).await;
    let installation = seed::installation(db).await;
    seed::link(db, user, installation).await;
    let repo = seed::repository(db, installation, user, "tester/app").await;
    seed::live_index(db, repo, installation, "tester/app", "aaaa").await;
    let conversation = seed::conversation(db, user, repo, installation, "tester/app").await;

    let body = serde_json::json!({
        "action": "deleted",
        "installation": { "id": installation },
    })
    .to_string();
    let res = stack.webhook("installation", &body).await;

    assert_eq!(res.status(), 204);
    assert!(!read::has_installation(db, installation).await);
    assert!(
        support::eventually(Duration::from_secs(5), || async {
            !read::has_live_index(db, repo).await && !read::has_conversation(db, conversation).await
        })
        .await,
        "the index and the conversation should be purged"
    );
}

#[tokio::test]
#[ignore = "needs the local stack (docker-compose.dev.yml)"]
async fn uninstalling_purges_even_when_nobody_is_linked_to_the_installation() {
    let stack = start().await;
    let _listeners = [
        justaskrepo::modules::chat::subscribe(&stack.ctx).await,
        justaskrepo::modules::indexing::subscribe(&stack.ctx).await,
    ];
    let db = stack.db();
    // The user's link is gone (a login already reconciled it away), but the
    // index and their conversation about the repository are still here.
    let user = seed::user(db).await;
    let installation = seed::installation(db).await;
    let repo = seed::repository(db, installation, user, "tester/app").await;
    seed::live_index(db, repo, installation, "tester/app", "aaaa").await;
    let conversation = seed::conversation(db, user, repo, installation, "tester/app").await;

    let body = serde_json::json!({
        "action": "deleted",
        "installation": { "id": installation },
    })
    .to_string();
    let res = stack.webhook("installation", &body).await;

    assert_eq!(res.status(), 204);
    assert!(
        support::eventually(Duration::from_secs(5), || async {
            !read::has_live_index(db, repo).await && !read::has_conversation(db, conversation).await
        })
        .await,
        "the index and the conversation should be purged"
    );
}
