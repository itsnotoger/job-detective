//! Integration tests for the job-detective backend.
//!
//! These tests hit a **running backend** via real HTTP against the
//! **production database** — no in-memory SQLite, no inline schema. The
//! backend must run with the mock provider: `check_backend` asserts
//! `provider == "mock"` (deterministic responses).
//!
//! Each scenario is a `TreeSpec` replayed by `Forest::grow` over the public
//! API, and each `grow` uses a **fresh conversation UUID** —
//! `TEST_CONVERSATION_ID` is a pollution sentinel, not the test
//! conversation. `Forest::assert_clean()` counts the sentinel rows, panics
//! terminal on stale data (catching test pollution), and sweeps only when
//! the DB is already clean.

mod applications;
mod app_refetch;
mod calibration;
mod conversation_applications;
mod error_surface;
mod execute_sql;
mod job_links;
mod query;
mod smoke;
mod test_scenarios;
mod testkit;
