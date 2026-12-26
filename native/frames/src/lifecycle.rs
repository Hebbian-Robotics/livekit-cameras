use livekit::{
    RoomError, RoomEvent,
    prelude::TrackSid,
    publication::RemoteTrackPublication,
    track::{RemoteTrack, RemoteVideoTrack},
};

pub(super) struct Subscription {
    pub track: RemoteVideoTrack,
    pub publication: RemoteTrackPublication,
    pub camera_name: String,
}

pub(super) enum Action {
    StartOrReplace(Subscription),
    Stop(TrackSid),
    Disconnect(RoomError),
    Ignore,
}

pub(super) fn decide(event: Option<RoomEvent>) -> Action {
    match event {
        Some(RoomEvent::TrackSubscribed {
            track: RemoteTrack::Video(track),
            participant,
            publication,
        }) => Action::StartOrReplace(Subscription {
            track,
            publication,
            camera_name: participant.identity().to_string(),
        }),
        Some(RoomEvent::TrackUnsubscribed {
            track: RemoteTrack::Video(track),
            ..
        }) => Action::Stop(track.sid()),
        Some(RoomEvent::Disconnected { reason }) => Action::Disconnect(RoomError::Internal(
            format!("LiveKit room disconnected: {reason:?}"),
        )),
        None => Action::Disconnect(RoomError::Internal(
            "LiveKit room event stream closed".to_owned(),
        )),
        Some(_) => Action::Ignore,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use livekit::DisconnectReason;

    #[test]
    fn reconnecting_keeps_receivers_but_terminal_events_end_the_session() {
        assert!(matches!(
            decide(Some(RoomEvent::Reconnecting)),
            Action::Ignore
        ));
        assert!(
            matches!(decide(Some(RoomEvent::Disconnected { reason: DisconnectReason::JoinFailure })),
            Action::Disconnect(RoomError::Internal(detail)) if detail == "LiveKit room disconnected: JoinFailure")
        );
        assert!(
            matches!(decide(None), Action::Disconnect(RoomError::Internal(detail)) if detail == "LiveKit room event stream closed")
        );
    }
}
