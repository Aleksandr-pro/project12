//! Local HTTP/JSON API and the mobile web interface.
//!
//! Why a server instead of a phone-specific codebase: the phone UI, the desktop
//! CLI and any future client all talk to the *same* core. Replacing the
//! interface never means rebuilding the system, and the interface can be
//! updated on the phone without reinstalling anything.
//!
//! Everything binds to localhost by default. Binding to a wider address requires
//! an explicit token; the API refuses unauthenticated requests when one is set.

pub mod api;
pub mod http;
pub mod update;

pub use api::{is_loopback, ApiHandler, ServerConfig, MOBILE_ROOT};
pub use http::{serve, Handler, Request, Response};
pub use update::{
    apply_manifest, load_manifest, rollback, Manifest, ManifestPayload, UpdateReport,
};
