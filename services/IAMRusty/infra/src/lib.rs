//! Infrastructure layer: implementations of domain ports
//!
//! This crate provides implementations for the interfaces defined in the domain layer,
//! connecting the business logic to the outside world (databases, external services, etc.).

pub mod auth;
pub mod event_adapter;
pub mod repository;
pub mod reset_delivery;
pub mod signing;
pub mod token;
pub mod transaction;

// Re-export database functionality from rustycog-db
pub use rustycog::db;

// Re-export event functionality from rustycog-events for internal use
pub use rustycog::events as rustycog_event;
