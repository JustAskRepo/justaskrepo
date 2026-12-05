// The one REST API version every GitHub client in the process asks for. A
// response shape changes between versions, so two modules pinned to different
// ones would disagree about the same repository; one constant means they
// cannot, and moving to a new version is one edit and one test run.

pub const API: &str = "https://api.github.com";
pub const API_VERSION: &str = "2026-03-10";
pub const ACCEPT_JSON: &str = "application/vnd.github+json";
