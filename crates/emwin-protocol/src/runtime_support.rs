//! Shared runtime infrastructure for receiver implementations.
//!
//! This module provides common utilities used by both QBT and Weather Wire receivers,
//! including the runtime lifecycle management, event streaming, and backpressure tracking.

use futures::{Stream, stream};
use std::pin::Pin;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, watch};

#[cfg(not(test))]
const STOP_WAIT_TIMEOUT: Duration = Duration::from_secs(5);
#[cfg(test)]
const STOP_WAIT_TIMEOUT: Duration = Duration::from_millis(100);

/// Type alias for receiver event streams.
///
/// This is a pinned boxed stream that yields results of events or errors.
pub(crate) type ReceiverEventStream<TEvent, TError> =
    Pin<Box<dyn Stream<Item = Result<TEvent, TError>> + Send + 'static>>;

pub(crate) fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Keeps a pending overflow report out of the bounded data queue.
pub(crate) struct EventSender<T> {
    /// Carries ordinary events and transport errors in order.
    data: mpsc::Sender<T>,
    /// Holds at most one backpressure report.
    warning: mpsc::Sender<T>,
}

/// Drains data before reporting queue overflow.
#[derive(Debug)]
pub(crate) struct EventReceiver<T> {
    /// Receives the configured number of buffered events.
    data: mpsc::Receiver<T>,
    /// Receives reports without consuming data capacity.
    warning: mpsc::Receiver<T>,
}

/// Creates one bounded event queue and one separate warning slot per receiver.
pub(crate) fn event_channel<T>(capacity: usize) -> (EventSender<T>, EventReceiver<T>) {
    // Preserve the caller's full event budget, even at capacity one.
    let (data_tx, data_rx) = mpsc::channel(capacity);
    // The producer aggregates further drops while this slot is occupied.
    let (warning_tx, warning_rx) = mpsc::channel(1);
    (
        EventSender {
            data: data_tx,
            warning: warning_tx,
        },
        EventReceiver {
            data: data_rx,
            warning: warning_rx,
        },
    )
}

impl<T> EventReceiver<T> {
    /// Returns the next event, or a deferred warning when no data is ready.
    pub(crate) async fn recv(&mut self) -> Option<T> {
        tokio::select! {
            biased;
            Some(event) = self.data.recv() => Some(event),
            Some(warning) = self.warning.recv() => Some(warning),
            else => None,
        }
    }
}

/// Runtime state management for receiver implementations.
///
/// Tracks whether the receiver is running, holds the event channel receiver,
/// shutdown signal sender, and the background task join handle.
#[derive(Debug)]
pub(crate) struct ReceiverRuntime<TEvent, TError> {
    running: bool,
    /// Stores both queues until the single consumer subscribes.
    event_rx: Option<EventReceiver<Result<TEvent, TError>>>,
    shutdown_tx: Option<watch::Sender<bool>>,
    join_handle: Option<tokio::task::JoinHandle<()>>,
}

impl<TEvent, TError> Default for ReceiverRuntime<TEvent, TError> {
    fn default() -> Self {
        Self {
            running: false,
            event_rx: None,
            shutdown_tx: None,
            join_handle: None,
        }
    }
}

/// Treats a lost sender as a shutdown request even if the stored value is false.
pub(crate) fn shutdown_requested(rx: &watch::Receiver<bool>) -> bool {
    *rx.borrow() || rx.has_changed().is_err()
}

/// Signals the task before detaching its handle when the owner goes away.
impl<TEvent, TError> Drop for ReceiverRuntime<TEvent, TError> {
    /// Requests cooperative termination without blocking the caller.
    fn drop(&mut self) {
        self.request_shutdown();
    }
}

impl<TEvent, TError> ReceiverRuntime<TEvent, TError> {
    /// Notifies any active connection, session or retry wait.
    fn request_shutdown(&self) {
        if let Some(tx) = &self.shutdown_tx {
            let _ = tx.send(true);
        }
    }

    /// Returns whether the receiver is currently running.
    pub(crate) fn is_running(&self) -> bool {
        self.running
    }

    /// Installs the runtime components.
    ///
    /// Takes ownership of the event channel receiver, shutdown signal sender,
    /// and background task join handle, marking the runtime as running.
    pub(crate) fn install(
        &mut self,
        event_rx: EventReceiver<Result<TEvent, TError>>,
        shutdown_tx: watch::Sender<bool>,
        join_handle: tokio::task::JoinHandle<()>,
    ) {
        self.event_rx = Some(event_rx);
        self.shutdown_tx = Some(shutdown_tx);
        self.join_handle = Some(join_handle);
        self.running = true;
    }

    /// Stops the receiver runtime gracefully.
    ///
    /// Sends shutdown signal, awaits the background task completion, and
    /// cleans up runtime state.
    pub(crate) async fn stop(&mut self) -> bool {
        if !self.running {
            return false;
        }

        self.request_shutdown();

        let mut timed_out = false;
        if let Some(handle) = self.join_handle.take() {
            let mut handle = handle;
            if tokio::time::timeout(STOP_WAIT_TIMEOUT, &mut handle)
                .await
                .is_err()
            {
                timed_out = true;
                handle.abort();
                let _ = handle.await;
            }
        }

        self.running = false;
        self.shutdown_tx = None;
        timed_out
    }

    /// Takes the event stream, returning an error if already taken.
    ///
    /// Converts the event receiver into a pinned stream for consumption.
    pub(crate) fn take_events(
        &mut self,
        already_taken_error: TError,
    ) -> Result<ReceiverEventStream<TEvent, TError>, TError>
    where
        TEvent: Send + 'static,
        TError: Send + 'static,
    {
        let rx = self.event_rx.take().ok_or(already_taken_error)?;
        Ok(Box::pin(stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|item| (item, rx))
        })))
    }
}

/// Tracks backpressure events for event queue overflow.
///
/// Maintains counters for total dropped events and events since the last
/// warning report was emitted.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BackpressureTracker {
    event_queue_drop_total: u64,
    dropped_since_last_report: u64,
}

impl BackpressureTracker {
    /// Returns the total number of events dropped due to queue overflow.
    pub(crate) fn event_queue_drop_total(&self) -> u64 {
        self.event_queue_drop_total
    }

    /// Returns the number of events dropped since the last warning report.
    pub(crate) fn dropped_since_last_report(&self) -> u64 {
        self.dropped_since_last_report
    }
}

/// Attempts to send an event and reports backpressure through warning events when possible.
///
/// The helper keeps the queue-full policy centralized so runtimes can share one accounting model
/// without duplicating sender error handling.
pub(crate) fn try_send_with_backpressure_warning<
    TEvent,
    TError,
    FBuildWarning,
    FOnWarningSent,
    FOnDrop,
>(
    event_tx: &EventSender<Result<TEvent, TError>>,
    event: Result<TEvent, TError>,
    tracker: &mut BackpressureTracker,
    build_warning: FBuildWarning,
    on_warning_sent: FOnWarningSent,
    on_drop: FOnDrop,
) where
    FBuildWarning: FnOnce(&BackpressureTracker) -> TEvent,
    FOnWarningSent: FnOnce(),
    FOnDrop: FnOnce(&BackpressureTracker),
{
    match event_tx.data.try_send(event) {
        Ok(()) => {
            if tracker.dropped_since_last_report > 0
                && let Ok(slot) = event_tx.warning.try_reserve()
            {
                slot.send(Ok(build_warning(tracker)));
                tracker.dropped_since_last_report = 0;
                on_warning_sent();
            }
        }
        Err(TrySendError::Full(_)) => {
            tracker.event_queue_drop_total = tracker.event_queue_drop_total.saturating_add(1);
            tracker.dropped_since_last_report = tracker.dropped_since_last_report.saturating_add(1);
            on_drop(tracker);
        }
        Err(TrySendError::Closed(_)) => {}
    }
}
