//! `TEST_CONVERSATION_ID` is a pollution sentinel, not the test
//! conversation: every `grow` uses a fresh UUID, so this fixed ID is a
//! canary no legitimate test writes — its presence means an earlier test's
//! cleanup failed. `Forest::assert_clean()` panics if it is present and
//! sweeps only when the DB is already clean.
#![recursion_limit = "256"]

mod app_refetch;
mod applications;
mod calibration;
mod conversation_applications;
mod delete;
mod env_layering;
mod error_surface;
mod generation_guard;
mod generations;
mod get_question;
mod job_links;
mod markers;
mod provisional_node;
mod query;
mod query_sql;
mod rename;
mod run_continuation;
mod smoke;
mod test_scenarios;
mod testkit;
mod tool_flows;
