use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::shared_kernel::{
    domain_events::DomainEvent,
    types::{ConversationId, CorrelationId, UserId},
};

/// Someone started a conversation. Nothing listens yet; it is the hook for
/// usage accounting and onboarding nudges, which belong to other modules.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConversationCreatedEvent {
    pub conversation_id: ConversationId,
    pub user_id: UserId,
    pub occurred_at: DateTime<Utc>,
    pub correlation_id: CorrelationId,
}

impl ConversationCreatedEvent {
    #[must_use]
    pub fn new(conversation_id: ConversationId, user_id: UserId, now: DateTime<Utc>) -> Self {
        Self {
            conversation_id,
            user_id,
            occurred_at: now,
            correlation_id: CorrelationId::new(),
        }
    }
}

impl DomainEvent for ConversationCreatedEvent {
    fn event_name(&self) -> &'static str {
        "chat.conversation_created"
    }

    fn correlation_id(&self) -> CorrelationId {
        self.correlation_id
    }
}
