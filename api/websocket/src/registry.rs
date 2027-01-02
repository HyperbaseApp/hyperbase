use ahash::{HashMap, HashMapExt, HashSet};
use tokio::sync::mpsc;

use crate::{
    message::{Message, Target},
    session::UserSession,
    ConnectionId,
};

/// Everything the server remembers about its open connections.
pub(crate) struct ConnectionRegistry {
    sessions: HashMap<ConnectionId, mpsc::UnboundedSender<Message>>,
    user_sessions: HashMap<ConnectionId, UserSession>,
    subscribers: HashMap<Target, HashSet<ConnectionId>>,
}

impl ConnectionRegistry {
    pub(crate) fn new() -> Self {
        Self {
            sessions: HashMap::new(),
            user_sessions: HashMap::new(),
            subscribers: HashMap::new(),
        }
    }

    pub(crate) fn insert(
        &mut self,
        user_session: UserSession,
        target: Target,
        connection_id: ConnectionId,
        connection_tx: mpsc::UnboundedSender<Message>,
    ) {
        self.sessions.insert(connection_id, connection_tx);
        self.user_sessions.insert(connection_id, user_session);
        self.subscribers
            .entry(target)
            .or_default()
            .insert(connection_id);
    }

    pub(crate) fn remove(&mut self, connection_id: &ConnectionId) {
        self.sessions.remove(connection_id);
        self.user_sessions.remove(connection_id);
        // Drop targets without subscribers too, otherwise every collection that
        // was ever subscribed to stays in the map.
        self.subscribers.retain(|_, connection_ids| {
            connection_ids.remove(connection_id);
            !connection_ids.is_empty()
        });
    }

    pub(crate) fn session(
        &self,
        connection_id: &ConnectionId,
    ) -> Option<&mpsc::UnboundedSender<Message>> {
        self.sessions.get(connection_id)
    }

    pub(crate) fn user_session(&self, connection_id: &ConnectionId) -> Option<&UserSession> {
        self.user_sessions.get(connection_id)
    }

    pub(crate) fn subscribers(&self, target: &Target) -> Option<&HashSet<ConnectionId>> {
        self.subscribers.get(target)
    }
}

#[cfg(test)]
mod tests {
    use tokio::sync::mpsc;
    use uuid::Uuid;

    use super::ConnectionRegistry;
    use crate::{message::Target, session::UserSession, ConnectionId};

    fn connect(registry: &mut ConnectionRegistry, target: Target) -> ConnectionId {
        let connection_id = Uuid::now_v7();
        let (tx, _) = mpsc::unbounded_channel();
        registry.insert(
            UserSession::Admin(Uuid::now_v7()),
            target,
            connection_id,
            tx,
        );
        connection_id
    }

    #[test]
    fn nothing_is_kept_after_every_connection_closes() {
        let mut registry = ConnectionRegistry::new();
        let mut connection_ids = Vec::new();
        for _ in 0..50 {
            connection_ids.push(connect(&mut registry, Target::Log));
            connection_ids.push(connect(&mut registry, Target::Collection(Uuid::now_v7())));
        }
        for connection_id in &connection_ids {
            registry.remove(connection_id);
        }

        let kept_ids: usize = registry.subscribers.values().map(|ids| ids.len()).sum();
        assert_eq!(
            (
                registry.sessions.len(),
                registry.user_sessions.len(),
                registry.subscribers.len(),
                kept_ids
            ),
            (0, 0, 0, 0)
        );
    }

    #[test]
    fn closing_one_connection_keeps_the_others() {
        let mut registry = ConnectionRegistry::new();
        let target = Target::Collection(Uuid::now_v7());
        let closed = connect(&mut registry, target.clone());
        let same_target = connect(&mut registry, target.clone());
        let other_target = connect(&mut registry, Target::Log);

        registry.remove(&closed);
        // Closing twice, or closing an unknown connection, must be harmless
        registry.remove(&closed);

        assert!(registry.session(&closed).is_none());
        assert!(registry.user_session(&closed).is_none());
        for (target, connection_id) in [(target, same_target), (Target::Log, other_target)] {
            assert!(registry.session(&connection_id).is_some());
            assert!(registry.user_session(&connection_id).is_some());
            let ids = registry.subscribers(&target).unwrap();
            assert_eq!(ids.len(), 1);
            assert!(ids.contains(&connection_id));
        }
    }
}
