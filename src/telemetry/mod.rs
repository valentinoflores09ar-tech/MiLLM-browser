//! Telemetría opt-in sanitizada y flujo de feedback ("Sugerir función") (Fase 5).

pub mod feedback;

pub use feedback::{
    build_crash_report_link, build_feature_suggestion, build_sanitized_report,
    is_telemetry_enabled, set_telemetry_enabled, FeedbackLink, TelemetryStatus,
    DEFAULT_GITHUB_REPO,
};
