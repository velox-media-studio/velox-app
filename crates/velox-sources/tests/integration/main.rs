#[path = "../common/mod.rs"]
mod common;

mod address_options;
mod browse;
mod connection_updates;
#[path = "../../../velox-mediaserver/tests/common/mod.rs"]
mod fake_server;
mod faults;
mod listing_cache_and_suggestions;
mod manager;
mod manager_checks_and_lifecycle;
mod media_server;
mod perf;
mod random_stress;
mod removal_and_concurrency;
mod status_and_scan;
mod status_retry_and_cache;
mod webdav_connect;
