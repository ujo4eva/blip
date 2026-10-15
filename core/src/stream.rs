//! The receive-and-reconnect loop, as a testable seam.
//!
//! The production bug this guards against: when the websocket dropped (a
//! network hiccup), the receive loop returned and the client went
//! permanently deaf while the window kept running. The loop below never
//! gives up: on stream end or factory error it logs and retries after
//! `retry`. Regression-tested with a mock stream factory in
//! `tests/regression.rs::stream_loop_*`.

use std::{future::Future, time::Duration};

use futures::{pin_mut, Stream, StreamExt};

/// Run `make_stream` up to `max_connections` times, handling every item and
/// reconnecting (after `retry`) when a stream ends or the factory errors.
///
/// `max_connections` exists for tests; production passes `usize::MAX`.
pub async fn run_stream_loop<T, E, S, F, Fut, OnItem, OnItemFut>(
    mut make_stream: F,
    retry: Duration,
    max_connections: usize,
    mut on_item: OnItem,
    mut on_error: impl FnMut(&str),
) where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<S, E>>,
    S: Stream<Item = T>,
    E: std::fmt::Display,
    OnItem: FnMut(T) -> OnItemFut,
    OnItemFut: Future<Output = ()>,
{
    for attempt in 0..max_connections {
        match make_stream().await {
            Ok(stream) => {
                pin_mut!(stream);
                let mut items = 0;
                while let Some(item) = stream.next().await {
                    items += 1;
                    on_item(item).await;
                }
                on_error(&format!(
                    "message stream ended after {items} items (connection {}); retrying in {:?}",
                    attempt + 1,
                    retry
                ));
            }
            Err(e) => on_error(&format!(
                "message stream error on connection {}: {e}; retrying in {:?}",
                attempt + 1,
                retry
            )),
        }
        if attempt + 1 < max_connections {
            tokio::time::sleep(retry).await;
        }
    }
}
