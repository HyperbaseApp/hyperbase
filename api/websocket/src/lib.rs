use std::time::Duration;

use anyhow::Result;
use broadcaster::WebSocketBroadcaster;
use connection::{Connection, WebSocketConnection};
use context::ApiWebSocketCtx;
use handler::WebSocketHandler;
use hb_dao::{collection_rule::CollectionPermission, token::TokenDao};
use message::{Message, Target};
use registry::ConnectionRegistry;
use session::UserSession;
use tokio::{sync::mpsc, task::JoinHandle};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

mod connection;
mod registry;

pub mod broadcaster;
pub mod context;
pub mod handler;
pub mod message;
pub mod session;

pub type ConnectionId = Uuid;
pub type UserId = Uuid;
pub type TokenId = Uuid;
pub type AdminId = Uuid;

pub struct ApiWebSocketServer {
    ctx: ApiWebSocketCtx,

    registry: ConnectionRegistry,

    connection_rx: mpsc::UnboundedReceiver<Connection>,
    broadcast_rx: mpsc::UnboundedReceiver<Message>,
}

impl ApiWebSocketServer {
    pub fn new(
        ctx: ApiWebSocketCtx,

        heartbeat_interval: &Duration,
        client_timeout: &Duration,
    ) -> (Self, WebSocketHandler, WebSocketBroadcaster) {
        hb_log::info(Some("⚡"), "[ApiWebSocketServer] Initializing component");

        let (connection_tx, connection_rx) = mpsc::unbounded_channel();
        let (broadcast_tx, broadcast_rx) = mpsc::unbounded_channel();

        let connection = WebSocketConnection::new(connection_tx);
        let publisher = WebSocketBroadcaster::new(broadcast_tx);
        let handler = WebSocketHandler::new(
            connection,
            publisher.clone(),
            heartbeat_interval,
            client_timeout,
        );

        (
            Self {
                ctx,

                registry: ConnectionRegistry::new(),

                connection_rx,
                broadcast_rx,
            },
            handler,
            publisher,
        )
    }

    pub fn run(mut self, cancel_token: CancellationToken) -> JoinHandle<()> {
        hb_log::info(Some("💫"), "[ApiWebSocketServer] Running component");

        tokio::spawn((|| async move {
            loop {
                tokio::select! {
                    _ = cancel_token.cancelled() => {
                        break;
                    }
                    _ = tokio::signal::ctrl_c() => {
                        break;
                    }
                    connection = self.connection_rx.recv() => {
                        if let Some(connection) = connection {
                            match connection {
                                Connection::Connect {
                                    user_session,
                                    target,
                                    connection_id,
                                    connection_tx,
                                } => self.registry.insert(
                                    user_session,
                                    target,
                                    connection_id,
                                    connection_tx,
                                ),
                                Connection::Disconnect(connection_id) => self.registry.remove(&connection_id),
                            }
                        } else {
                            break;
                        }
                    }
                    broadcast = self.broadcast_rx.recv() => {
                        if let Some(message) = broadcast {
                            let _ = self.broadcast(message).await;
                        } else {
                            break;
                        }
                    }
                }
            }

            hb_log::info(None, "[ApiWebSocketServer] Shutting down component");
        })())
    }

    async fn broadcast(&self, message: Message) -> Result<()> {
        if let Some(connection_ids) = self.registry.subscribers(&message.target) {
            for connection_id in connection_ids {
                if let Some(user_session) = self.registry.user_session(connection_id) {
                    if let UserSession::Token(token_id, user_id) = user_session {
                        if message.created_by.is_none() {
                            continue;
                        }
                        if let Target::Collection(collection_id) = &message.target {
                            let token_data = TokenDao::db_select(self.ctx.db(), token_id).await?;
                            if let Some(permission) = token_data
                                .is_allow_find_many_records(self.ctx.db(), collection_id)
                                .await
                            {
                                if permission == CollectionPermission::None {
                                    continue;
                                }
                                if permission == CollectionPermission::SelfMade
                                    && &message.created_by != user_id
                                {
                                    continue;
                                }
                            } else {
                                continue;
                            }
                        } else {
                            continue;
                        }
                    }

                    if let Some(connection_tx) = self.registry.session(connection_id) {
                        let _ = connection_tx.send(message.clone());
                    }
                }
            }
        }

        Ok(())
    }
}
