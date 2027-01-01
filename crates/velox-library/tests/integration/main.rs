#[path = "../common/mod.rs"]
mod common;

mod artwork_sync;
mod edge_cases;
mod episode_numbering;
mod failures_probe_privacy;
#[path = "../../../velox-mediaserver/tests/common/mod.rs"]
mod fake_server;
mod first_full_scan;
mod follow_completion_and_scan;
mod images;
mod kill_resume;
mod lifecycle_and_follow;
mod media_info;
mod media_server;
mod media_server_fixes;
mod media_server_scale;
mod names_only;
mod nfo_and_completion_edges;
mod nfo_and_status;
mod own_films;
mod perf;
mod perf_rescan;
mod progress_and_cancel;
mod real_server;
mod rematch;
mod scenarios;
mod second_run;
mod server_progress;
mod smoke;
