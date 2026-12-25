//! Library crate for `amir_tools_bot` exposing all internal modules cleanly
//! for integration tests, benchmarks, and the `amir_tools_bot` binary.

pub mod accel_server;
pub mod admin;
pub mod agy_image;
pub mod ai;
pub mod banner_art;
pub mod banner_atlas_meta;
pub mod cloud_db;
pub mod config;
pub mod daemons;
pub mod db;
pub mod games;
pub mod group;
pub mod group_v2;
pub mod guest_inline;
pub mod innovations;
pub mod market;
pub mod mtproto;
pub mod muse_media;
pub mod premium;
pub mod router_cb;
pub mod router_cmd;
pub mod router_media;
pub mod security;
pub mod skills_9router;
pub mod spam;
pub mod state_machine;
pub mod tg;
pub mod ui_hubs;
pub mod web_tools;
