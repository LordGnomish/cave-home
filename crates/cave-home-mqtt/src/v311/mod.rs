//! MQTT 3.1.1 on the server side — clean-room from the OASIS Standard
//! "MQTT Version 3.1.1" (29 October 2014).
//!
//! [`crate::codec`] reads and writes the fourteen 3.1.1 control packets, but
//! it stops a CONNECT at the client identifier and accepts frames a server
//! has to refuse. The [`Broker`](crate::broker::Broker) speaks MQTT 5.0
//! packets only. This module is what lies between a 3.1.1 client and the
//! broker, without any I/O:
//!
//! * [`inbound`] — [`opening`] tells from the first frame which protocol a
//!   connection asks for; [`connect_packet`] reads the whole CONNECT (Will,
//!   user name, password) and [`client_packet`] every later packet, both
//!   enforcing what the specification makes the server enforce, and both
//!   ending in the broker's 5.0 packet types.
//!
//! Section numbers and `[MQTT-x.y.z-n]` conformance statements in this
//! module refer to the 3.1.1 standard unless "5.0" is named.

pub mod inbound;

pub use inbound::{
    ConnectV311, Opening, Violation, WillV311, client_packet, connect_packet, frame_length, opening,
};
