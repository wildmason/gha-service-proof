//! GitHub Actions service-container compatibility checks for offline CI systems.
//!
//! `gha-service-proof` models `jobs.<job_id>.services` and service readiness
//! surfaces as receipt-backed data that local runners can attach to workflow
//! provenance.

mod engine;
mod model;
mod render;
mod workflow;

pub use engine::{
    CheckWorkflowOptions, PlanOptions, ProbeOptions, SyntheticService, check_workflows,
    plan_services, probe_service,
};
pub use model::{CredentialsPlan, OutputFormat, RunnerOs};
pub use render::render_receipt;

pub const TOOL_NAME: &str = "gha-service-proof";
pub const TOOL_VERSION: &str = env!("CARGO_PKG_VERSION");
