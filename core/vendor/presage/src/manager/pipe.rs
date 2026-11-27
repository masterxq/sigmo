// SPDX-License-Identifier: AGPL-3.0-only
// Sigmo: incoming requests of the authenticated websocket, acknowledged after processing.
//
// libsignal-service's `MessagePipe` acknowledges an envelope before it is handed out, so a receive loop that
// is interrupted between the acknowledgement and storing the message loses it. Here the acknowledgement of
// an envelope is held back until the consumer asks for the next item (it has processed the previous one);
// an envelope that was never acknowledged is delivered again on the next connection.

use futures::channel::oneshot;
use futures::{future, FutureExt, StreamExt};
use libsignal_service::messagepipe::{
    Envelope, Incoming, WebSocketRequestMessage, WebSocketResponseMessage,
};
use libsignal_service::prelude::ProtobufMessage;
use libsignal_service::push_service::ServiceError;
use libsignal_service::websocket::{self, SignalWebSocket};

type Responder = oneshot::Sender<WebSocketResponseMessage>;

pub(crate) struct AckedPipe {
    ws: SignalWebSocket<websocket::Identified>,
    pending: Option<(WebSocketResponseMessage, Responder)>,
}

impl AckedPipe {
    pub(crate) fn new(ws: SignalWebSocket<websocket::Identified>) -> Self {
        Self { ws, pending: None }
    }

    /// Acknowledges the envelope handed out last. Call when it has been processed.
    pub(crate) fn ack(&mut self) {
        if let Some((response, responder)) = self.pending.take() {
            let _ = responder.send(response);
        }
    }

    /// The next envelope or queue-empty marker; `None` once the websocket is closed. An envelope stays
    /// unacknowledged until the following `ack`.
    pub(crate) async fn next(&mut self) -> Option<Result<Incoming, ServiceError>> {
        debug_assert!(self.pending.is_none(), "previous envelope not acknowledged");
        loop {
            let (request, responder) = self.next_request().await?;
            let response = WebSocketResponseMessage::from_request(&request);
            if request.is_signal_service_envelope() {
                let decoded = match request.body.as_deref() {
                    Some(body) => Envelope::decode(body).map_err(ServiceError::from),
                    None => Err(ServiceError::InvalidFrame {
                        reason: "request without body.",
                    }),
                };
                return Some(match decoded {
                    Ok(envelope) => {
                        self.pending = Some((response, responder));
                        Ok(Incoming::Envelope(envelope))
                    }
                    Err(error) => {
                        // Undecodable frames would come again forever.
                        let _ = responder.send(response);
                        Err(error)
                    }
                });
            }
            let _ = responder.send(response);
            if request.is_queue_empty() {
                return Some(Ok(Incoming::QueueEmpty));
            }
        }
    }

    async fn next_request(&mut self) -> Option<(WebSocketRequestMessage, Responder)> {
        let ws = &mut self.ws;
        future::poll_fn(|cx| {
            // `with_request_stream` only locks and calls the closure; it never waits.
            ws.with_request_stream(|stream| stream.poll_next_unpin(cx))
                .now_or_never()
                .expect("with_request_stream completes at once")
        })
        .await
    }
}
