mod auth;
mod config;
mod error;
mod modules;
mod state;

use std::net::SocketAddr;
use std::sync::Arc;
use axum::{
    http::{HeaderValue, Method},
    routing::get,
    Json, Router,
};
use serde::Serialize;
use sqlx::postgres::PgPoolOptions;
use tower_http::{cors::CorsLayer, trace::TraceLayer};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

use crate::{config::AppConfig, state::AppState};

#[derive(Serialize)]
struct HealthDto {
    service: &'static str,
    vendor: &'static str,
    version: &'static str,
    status: &'static str,
}

async fn health() -> Json<HealthDto> {
    Json(HealthDto {
        service: "Server Gatos Garage",
        vendor: "WolfTeI",
        version: env!("CARGO_PKG_VERSION"),
        status: "ok",
    })
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,server_gatos_garage=debug".into()),
        )
        .with(tracing_subscriber::fmt::layer())
        .init();

    let cfg = AppConfig::from_env().map_err(|e| {
        eprintln!("❌ [Server Gatos Garage] Error de configuración: {}", e);
        e
    })?;

    tracing::info!("Conectando a PostgreSQL...");
    let pool = PgPoolOptions::new()
        .max_connections(15)
        .connect(&cfg.database_url)
        .await?;

    // Ejecuta automáticamente la migración inicial idempotente
    sqlx::raw_sql(include_str!("../migrations/0001_init_ecosystem.sql"))
        .execute(&pool)
        .await?;
    tracing::info!("Esquema PostgreSQL verificado (Auth + RBAC + BHPH).");

    let allowed_origins: Vec<HeaderValue> = cfg
        .cors_allowed_origins
        .iter()
        .filter_map(|o| o.parse::<HeaderValue>().ok())
        .collect();

    let cors = CorsLayer::new()
        .allow_origin(allowed_origins)
        .allow_methods([Method::GET, Method::POST, Method::PUT, Method::DELETE, Method::OPTIONS])
        .allow_headers([
            axum::http::header::AUTHORIZATION,
            axum::http::header::CONTENT_TYPE,
            axum::http::header::ACCEPT,
        ]);

    let addr: SocketAddr = format!("{}:{}", cfg.host, cfg.port).parse()?;
    let app_state = AppState {
        db: pool,
        config: Arc::new(cfg),
    };

    let app = Router::new()
        .route("/api/v1/health", get(health))
        .nest("/api/v1/auth", auth::router())
        .nest("/api/v1/bhph", modules::bhph::router())
        .nest("/api/v1/garage", modules::garage::router())
        .nest("/api/v1/admin/migration", modules::migration::router())
        .layer(cors)
        .layer(TraceLayer::new_for_http())
        .with_state(app_state);

    tracing::info!("🚀 Server Gatos Garage (WolfTeI) escuchando en http://{}", addr);
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;
    Ok(())
}
