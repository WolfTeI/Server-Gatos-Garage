use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Serialize;

/// Errores tipados del servidor.
/// Cumple ISO 27032: los detalles técnicos van solo al log interno (`tracing`);
/// al cliente HTTP se le devuelve un mensaje seguro y genérico.
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("No autenticado")]
    Unauthorized,
    #[error("Acceso denegado para este rol")]
    Forbidden,
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    NotFound(String),
    #[error("Error interno de base de datos: {0}")]
    Database(#[from] sqlx::Error),
    #[error("Error interno: {0}")]
    Internal(String),
}

#[derive(Serialize)]
struct ErrorBody {
    error: String,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, client_msg) = match &self {
            ApiError::Unauthorized => (StatusCode::UNAUTHORIZED, "Credenciales inválidas o sesión expirada.".to_string()),
            ApiError::Forbidden => (StatusCode::FORBIDDEN, "No tenés permisos suficientes para realizar esta acción.".to_string()),
            ApiError::BadRequest(msg) => (StatusCode::BAD_REQUEST, msg.clone()),
            ApiError::NotFound(msg) => (StatusCode::NOT_FOUND, msg.clone()),
            ApiError::Database(err) => {
                tracing::error!(error = %err, "Fallo en consulta PostgreSQL");
                (StatusCode::INTERNAL_SERVER_ERROR, "Ocurrió un error al procesar la operación.".to_string())
            }
            ApiError::Internal(err) => {
                tracing::error!(error = %err, "Fallo interno en Server Gatos Garage");
                (StatusCode::INTERNAL_SERVER_ERROR, "Ocurrió un error interno en el servidor.".to_string())
            }
        };
        (status, Json(ErrorBody { error: client_msg })).into_response()
    }
}
