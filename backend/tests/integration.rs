//! Integration tests for the job-detective backend.
//!
//! These tests hit a **running backend** via HTTP against the **production database**.
//! No in-memory SQLite, no inline schema, no mock LLM — true integration testing.
//!
//! Each test is a spec: endpoints + arguments → expected state, with ASCII tables
//! describing the database before and after. The strategy section describes *what*
//! to verify at a high level; the implementation is a concise sequence of HTTP calls.
//!
//! All tests share a single fixed conversation ID (`TEST_CONVERSATION_ID`) that
//! **must not already exist** in the database. `Forest::assert_clean()` panics
//! on stale data (catching test pollution) then cleans up so the test can proceed.

mod insights;
mod query;
mod smoke;
mod test_scenarios;
mod testkit;
