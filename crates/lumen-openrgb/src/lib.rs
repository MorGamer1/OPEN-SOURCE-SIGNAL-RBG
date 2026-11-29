//! Async client for the OpenRGB SDK server (default `127.0.0.1:6742`).
//!
//! Written from the wire format found in OpenRGB's own `NetworkProtocol.h`,
//! `NetworkServer.cpp` and `RGBController.cpp` (see `docs/` in the repository
//! for the exact coordinates). Only talks to the server over TCP; no OpenRGB
//! code is included.
//!
//! Protocol versions 0..=5 are supported. Version 6 (current development
//! branch) changes device addressing to stable IDs and is intentionally not
//! negotiated: the client announces version 5 and the server downgrades.

mod client;
mod controller;
mod error;
pub mod proto;

pub use client::{Client, ConnectOptions, Event};
pub use controller::{
    parse_controller, Controller, DeviceType, Led, MatrixMap, Mode, Segment, Zone, ZoneType, COLOR_MODE_PER_LED,
    MODE_FLAG_HAS_PER_LED_COLOR,
};
pub use error::{Error, Result};
