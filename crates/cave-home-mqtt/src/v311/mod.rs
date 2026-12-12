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
//! * [`outbound`] — [`server_packet`] and [`server_frame`] turn the broker's
//!   5.0 packets into what a 3.1.1 client is sent, or into "close the
//!   connection" where 3.1.1 has no packet for it.
//!
//! How the two versions meet:
//!
//! * Clean Session 1 is Clean Start 1 with no Session Expiry Interval;
//!   Clean Session 0 is Clean Start 0 with Session Expiry Interval
//!   0xFFFFFFFF ([`ConnectV311::into_v5`]).
//! * Sessions and messages are not tied to a version: a message published
//!   by a 5.0 client reaches a 3.1.1 subscriber without its properties, a
//!   message published by a 3.1.1 client reaches a 5.0 subscriber with an
//!   empty property block, and a session can be taken over or resumed by a
//!   client of the other version.
//! * A 3.1.1 subscription has the 5.0 options that reproduce 3.1.1: No
//!   Local 0, Retain As Published 0, Retain Handling 0.
//!
//! Section numbers and `[MQTT-x.y.z-n]` conformance statements in this
//! module refer to the 3.1.1 standard unless "5.0" is named.

pub mod inbound;
pub mod outbound;

pub use inbound::{
    ConnectV311, Opening, Violation, WillV311, client_packet, client_packet_within, connect_packet,
    frame_length, opening,
};
pub use outbound::{
    Outbound, connack_return_code, server_frame, server_packet, suback_return_code,
};
