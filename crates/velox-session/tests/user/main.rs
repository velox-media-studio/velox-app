//! The session as a viewer and an app developer expect it to behave, written
//! from the design documents and the public API.

#[allow(dead_code)]
#[path = "../support/real_mpv.rs"]
mod mpv;

mod abuse;
mod files;
mod harness;
mod network;
mod server;
mod settings;
