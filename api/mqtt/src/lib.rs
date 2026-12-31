use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use context::ApiMqttCtx;
use model::payload::Payload;
use rumqttc::v5::{
    mqttbytes::{v5::Packet, QoS},
    AsyncClient, Event, EventLoop, MqttOptions,
};
use service::Service;
use tokio::{sync::mpsc, task::JoinHandle};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub mod context;
mod model;
mod service;
mod util;

const RECONNECT_DELAY: Duration = Duration::from_millis(500);

pub struct ApiMqttClient {
    client: AsyncClient,
    eventloop: EventLoop,
    topic: String,
    timeout: Duration,
    service: Service,
    payload_sender: mpsc::UnboundedSender<Payload>,
}

impl ApiMqttClient {
    pub fn new(
        host: &str,
        port: &u16,
        topic: &str,
        username: &str,
        password: &str,
        channel_capacity: &usize,
        timeout: &Duration,
        ctx: ApiMqttCtx,
    ) -> Self {
        hb_log::info(Some("⚡"), "[ApiMqttClient] Initializing component");

        let mut mqtt_opts = MqttOptions::new(format!("hyperbase-{}", Uuid::now_v7()), host, *port);
        mqtt_opts.set_credentials(username, password);

        let (client, eventloop) = AsyncClient::new(mqtt_opts, *channel_capacity);

        let (service, payload_sender) = Service::new(Arc::new(ctx));

        Self {
            client,
            eventloop,
            topic: topic.to_owned(),
            timeout: *timeout,
            service,
            payload_sender,
        }
    }

    pub fn run_none() -> JoinHandle<()> {
        hb_log::info(Some("⏩"), "[ApiMqttClient] Skipping component");

        tokio::spawn((|| async {})())
    }

    pub fn run(self, cancel_token: CancellationToken) -> JoinHandle<()> {
        hb_log::info(Some("💫"), "[ApiMqttClient] Running component");

        tokio::spawn((|| async move {
            let service = self.service.run();

            tokio::select! {
                _ = cancel_token.cancelled() => {}
                _ = tokio::signal::ctrl_c() => {}
                s = service => {
                    if let Err(err) = s {
                        hb_log::panic(None, &format!("[ApiMqttClient] Receiver service error: {err}"));
                    }
                }
                _ = Self::poll(&self.client, self.eventloop, &self.topic, self.timeout, self.payload_sender) => {}
            }

            hb_log::info(None, "[ApiMqttClient] Shutting down component");
            let _ = self.client.disconnect().await;
        })())
    }

    async fn poll(
        client: &AsyncClient,
        mut eventloop: EventLoop,
        topic: &str,
        timeout: Duration,
        payload_sender: mpsc::UnboundedSender<Payload>,
    ) {
        // Time of the first failure since the last successful event. Counting from here, and not
        // from the last event, keeps a quiet connection from timing out as soon as it drops.
        let mut disconnected_at = None;

        loop {
            if let Ok(event) = eventloop.poll().await {
                disconnected_at = None;
                if let Event::Incoming(packet) = &event {
                    if let Packet::ConnAck(_) = packet {
                        // The session is clean on every connection, so the broker drops the
                        // subscription on disconnect. Subscribe again each time we connect.
                        // `try_subscribe` is used because awaiting here would block the event loop.
                        match client.try_subscribe(topic, QoS::ExactlyOnce) {
                            Ok(_) => hb_log::info(
                                None,
                                &format!("[ApiMqttClient] Connected, subscribing to '{topic}'"),
                            ),
                            Err(err) => hb_log::error(
                                None,
                                &format!("[ApiMqttClient] Subscribe error: {err}"),
                            ),
                        }
                    } else if let Packet::Publish(publish) = packet {
                        match serde_json::from_slice::<Payload>(&publish.payload) {
                            Ok(payload) => {
                                if let Err(err) = payload_sender.send(payload) {
                                    hb_log::error(
                                        None,
                                        &format!("[ApiMqttClient] Send payload error: {err}"),
                                    );
                                }
                            }
                            Err(err) => hb_log::error(
                                None,
                                &format!("[ApiMqttClient] Payload deserialize error: {err}"),
                            ),
                        };
                    }
                }
                continue;
            }
            if disconnected_at.get_or_insert_with(Instant::now).elapsed() > timeout {
                hb_log::panic(None, "[ApiMqttClient] Failed to connect to MQTT broker");
            }
            tokio::time::sleep(RECONNECT_DELAY).await;
        }
    }
}
