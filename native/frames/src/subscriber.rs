use crate::{
    CameraFrames,
    lifecycle::{self, Action},
    receiver::Receiver,
};
use livekit::{Room, RoomOptions, prelude::TrackSid};
use std::collections::HashMap;
use tokio_util::sync::CancellationToken;

/// Subscribe to room video until cancelled or disconnected. The caller owns retries.
/// Tracks are removed and decoder tasks joined before returning.
///
/// # Errors
/// Returns a room connection or shutdown error.
pub async fn subscribe(
    url: &str,
    token: &str,
    frames: CameraFrames,
    stopped: CancellationToken,
) -> Result<(), livekit::RoomError> {
    let (room, mut events) = tokio::select! {
        () = stopped.cancelled() => return Ok(()),
        result = Room::connect(url, token, RoomOptions::default()) => result?,
    };
    let mut receivers = HashMap::<TrackSid, Receiver>::new();
    let session = stopped.child_token();
    let disconnect_error = loop {
        let event = tokio::select! {
            biased;
            () = stopped.cancelled() => break None,
            event = events.recv() => event,
        };
        match lifecycle::decide(event) {
            Action::StartOrReplace(subscription) => {
                let track_sid = subscription.track.sid();
                if let Some(previous) = receivers.remove(&track_sid) {
                    previous.stop().await;
                }
                receivers.insert(track_sid, Receiver::start(subscription, &frames, &session));
            }
            Action::Stop(track_sid) => {
                if let Some(receiver) = receivers.remove(&track_sid) {
                    receiver.stop().await;
                }
            }
            Action::Disconnect(error) => break Some(error),
            Action::Ignore => {}
        }
    };
    session.cancel();
    for receiver in receivers.into_values() {
        receiver.stop().await;
    }
    finish_subscribe(disconnect_error, room.close().await)
}

fn finish_subscribe(
    disconnect_error: Option<livekit::RoomError>,
    close_result: Result<(), livekit::RoomError>,
) -> Result<(), livekit::RoomError> {
    if let Some(error) = disconnect_error {
        return Err(error);
    }
    match close_result {
        Ok(()) | Err(livekit::RoomError::AlreadyClosed) => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::finish_subscribe;
    use livekit::RoomError;

    #[test]
    fn final_subscribe_result_handles_cancellation_and_close_races() {
        assert!(finish_subscribe(None, Ok(())).is_ok());
        assert!(finish_subscribe(None, Err(RoomError::AlreadyClosed)).is_ok());

        let disconnected = RoomError::Internal("disconnected".to_owned());
        assert!(matches!(
            finish_subscribe(Some(disconnected), Err(RoomError::AlreadyClosed)),
            Err(RoomError::Internal(detail)) if detail == "disconnected"
        ));

        assert!(matches!(
            finish_subscribe(None, Err(RoomError::Internal("close failed".to_owned()))),
            Err(RoomError::Internal(detail)) if detail == "close failed"
        ));
    }
}
