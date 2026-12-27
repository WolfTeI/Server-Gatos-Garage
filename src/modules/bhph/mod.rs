pub mod deals_routes;
pub mod financial_bulk_routes;
pub mod lifecycle_routes;
pub mod payments_routes;
pub mod queries;
pub mod reconciliation_routes;

use axum::{extract::DefaultBodyLimit, Router};
use crate::state::AppState;

/// Router maestro del módulo BHPH (`/api/v1/bhph/*`) unificando los 5 subdominios sobre PostgreSQL.
pub fn router() -> Router<AppState> {
    Router::new()
        .merge(deals_routes::router())
        .merge(lifecycle_routes::router())
        .merge(payments_routes::router())
        .merge(reconciliation_routes::router())
        .merge(financial_bulk_routes::router())
        .layer(DefaultBodyLimit::max(50 * 1024 * 1024))
}
