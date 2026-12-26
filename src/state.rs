use std::sync::Arc;
use sqlx::PgPool;
use crate::config::AppConfig;

/// Estado compartido inmutable inyectado en todos los handlers de Axum.
#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
    pub config: Arc<AppConfig>,
}
