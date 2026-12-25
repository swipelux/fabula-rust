//! For whoever writes an adapter: [`conformance::problems`] says what is wrong with it, and [`FakeApi`] stands in for the
//! system it reads.
//!
//! For whoever changes the kernel: [`Script`] is a source that does what a test tells it.

pub mod conformance;
mod script;
mod server;

pub use script::Script;
pub use server::{Asked, FakeApi, Told};
