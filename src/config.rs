use std::env;
use std::path::PathBuf;

/// Configuración tipada de `Server Gatos Garage` cargada estrictamente desde variables de entorno (`.env`).
/// Prohibido hardcodear secretos (OWASP Secret Management).
#[derive(Debug, Clone)]
pub struct AppConfig {
    pub host: String,
    pub port: u16,
    pub database_url: String,
    pub jwt_secret: String,
    pub jwt_access_exp_minutes: i64,
    pub jwt_refresh_exp_days: i64,
    pub cors_allowed_origins: Vec<String>,
    pub media_storage_dir: PathBuf,
}

impl AppConfig {
    /// Carga y valida la configuración desde el entorno; aborta el inicio si falta algún secreto crítico.
    pub fn from_env() -> Result<Self, String> {
        let _ = dotenvy::dotenv();

        let host = env::var("SERVER_HOST").unwrap_or_else(|_| "0.0.0.0".to_string());
        let port = env::var("SERVER_PORT")
            .ok()
            .and_then(|v| v.parse::<u16>().ok())
            .unwrap_or(8080);

        let database_url = env::var("DATABASE_URL")
            .map_err(|_| "Falta la variable obligatoria DATABASE_URL en el archivo .env".to_string())?;

        let jwt_secret = env::var("JWT_SECRET")
            .map_err(|_| "Falta la variable obligatoria JWT_SECRET en el archivo .env".to_string())?;
        if jwt_secret.trim().len() < 32 {
            return Err("JWT_SECRET debe tener al menos 32 caracteres aleatorios (CSPRNG).".to_string());
        }

        let jwt_access_exp_minutes = env::var("JWT_ACCESS_EXP_MINUTES")
            .ok()
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(30);

        let jwt_refresh_exp_days = env::var("JWT_REFRESH_EXP_DAYS")
            .ok()
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(7);

        let cors_allowed_origins = env::var("CORS_ALLOWED_ORIGINS")
            .unwrap_or_else(|_| "http://localhost:4200,http://localhost:1420".to_string())
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let media_storage_dir = PathBuf::from(
            env::var("MEDIA_STORAGE_DIR").unwrap_or_else(|_| "./storage/receipts".to_string()),
        );

        Ok(Self {
            host,
            port,
            database_url,
            jwt_secret,
            jwt_access_exp_minutes,
            jwt_refresh_exp_days,
            cors_allowed_origins,
            media_storage_dir,
        })
    }
}
