use crate::{
    test_helpers::init_zlm,
    webrtc::{ice_server_start, list_room_keepers, list_rooms, signaling_server_start},
};

#[test]
fn webrtc_list_rooms_and_keepers() {
    init_zlm();

    let rooms = list_rooms();
    let keepers = list_room_keepers();
    assert!(rooms.is_empty());
    assert!(keepers.is_empty());
}

#[test]
fn webrtc_signaling_and_ice_servers() {
    init_zlm();

    let sig_port = signaling_server_start(0, false);
    assert!(sig_port > 0);

    // Upstream `mk_ice_server_start` always returns `0` even when starting succeeds.
    let _ = ice_server_start(0);
}
