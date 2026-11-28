use axum::Json;
use protocol::HealthResponse;

/// Handles `GET /api/health`, returning a server liveness check (`{"status": "ok"}`).
pub(crate) async fn handle() -> Json<HealthResponse> {
    Json(HealthResponse::ok())
}
