use axum::{routing::get, Json, Router};
use serde::Serialize;

use crate::{auth::AuthUser, state::AppState};

#[derive(Serialize)]
struct ModuleStatus {
    module: &'static str,
    status: &'static str,
    description: &'static str,
}

/// Namespace reservado para la futura aplicación de Taller / Inventario de Gato's Garage & Ferni's Garage.
/// Comparte el mismo servidor, PostgreSQL y sistema de usuarios/roles JWT.
async fn garage_status(AuthUser(_claims): AuthUser) -> Json<ModuleStatus> {
    Json(ModuleStatus {
        module: "garage-workshop",
        status: "ready_for_expansion",
        description: "Módulo de Taller e Inventario de Gato's Garage preparado sobre el mismo núcleo PostgreSQL + RBAC.",
    })
}

/// Sub-router del módulo Garage (`/api/v1/garage/*`).
pub fn router() -> Router<AppState> {
    Router::new().route("/status", get(garage_status))
}
