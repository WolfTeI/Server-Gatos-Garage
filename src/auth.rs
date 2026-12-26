use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum::{
    extract::{FromRequestParts, State},
    http::{header::AUTHORIZATION, request::Parts},
    routing::{get, post},
    Json, Router,
};
use chrono::{Duration, Utc};
use jsonwebtoken::{decode, encode, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{error::ApiError, state::AppState};

/// Roles corporativos del ecosistema Gato's Garage / Ferni's Garage (Principio de Mínimo Privilegio - OWASP A01).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UserRole {
    /// Dirección / Gerencia: acceso total, gestión de usuarios e importación de paquetes.
    Admin,
    /// Administración / Cobranzas: operación diaria completa en BHPH (pagos, conciliación, notices, bulk).
    Operator,
    /// Contabilidad / Auditoría: acceso de solo lectura a tableros, estados de cuenta y exportación PDF/CSV.
    Accountant,
}

impl UserRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            UserRole::Admin => "admin",
            UserRole::Operator => "operator",
            UserRole::Accountant => "accountant",
        }
    }

    pub fn from_db(raw: &str) -> Self {
        match raw {
            "admin" => UserRole::Admin,
            "operator" => UserRole::Operator,
            _ => UserRole::Accountant,
        }
    }

    /// Verifica si el rol puede modificar datos operativos de cobranzas (Admin u Operator).
    pub fn can_write_operations(&self) -> bool {
        matches!(self, UserRole::Admin | UserRole::Operator)
    }

    /// Verifica si el rol tiene privilegios de administración del sistema.
    pub fn is_admin(&self) -> bool {
        matches!(self, UserRole::Admin)
    }
}

/// Claims firmados dentro del JWT (corta duración).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JwtClaims {
    pub sub: Uuid,
    pub username: String,
    pub role: UserRole,
    pub exp: usize,
    pub iat: usize,
}

/// Extractor de usuario autenticado para proteger rutas automáticamente en Axum.
#[derive(Debug, Clone)]
pub struct AuthUser(pub JwtClaims);

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let auth_header = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .ok_or(ApiError::Unauthorized)?;

        let token = auth_header
            .strip_prefix("Bearer ")
            .ok_or(ApiError::Unauthorized)?;

        let decoded = decode::<JwtClaims>(
            token,
            &DecodingKey::from_secret(state.config.jwt_secret.as_bytes()),
            &Validation::default(),
        )
        .map_err(|_| ApiError::Unauthorized)?;

        Ok(AuthUser(decoded.claims))
    }
}

/// Genera un hash Argon2id con salt CSPRNG (OWASP A07).
pub fn hash_password(plain: &str) -> Result<String, ApiError> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(plain.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| ApiError::Internal(e.to_string()))
}

/// Verifica una contraseña en tiempo constante contra un hash Argon2id.
pub fn verify_password(plain: &str, hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(plain.as_bytes(), &parsed)
        .is_ok()
}

#[derive(Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

#[derive(Deserialize)]
pub struct BootstrapAdminRequest {
    pub username: String,
    pub full_name: String,
    pub password: String,
}

#[derive(Serialize)]
pub struct AuthResponse {
    pub access_token: String,
    pub expires_in_seconds: i64,
    pub user: UserProfileDto,
}

#[derive(Serialize)]
pub struct UserProfileDto {
    pub id: Uuid,
    pub username: String,
    pub full_name: String,
    pub role: UserRole,
}

/// Crea el primer administrador únicamente si la tabla `users` está vacía (primer despliegue en el VPS).
async fn bootstrap_first_admin(
    State(state): State<AppState>,
    Json(req): Json<BootstrapAdminRequest>,
) -> Result<Json<UserProfileDto>, ApiError> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&state.db)
        .await?;
    if count > 0 {
        return Err(ApiError::Forbidden);
    }
    if req.username.trim().len() < 3 || req.password.len() < 8 {
        return Err(ApiError::BadRequest(
            "El usuario debe tener al menos 3 caracteres y la contraseña mínimo 8.".to_string(),
        ));
    }

    let id = Uuid::new_v4();
    let password_hash = hash_password(&req.password)?;
    let username = req.username.trim().to_lowercase();

    sqlx::query(
        "INSERT INTO users (id, username, full_name, password_hash, role) VALUES ($1, $2, $3, $4, 'admin')",
    )
    .bind(id)
    .bind(&username)
    .bind(req.full_name.trim())
    .bind(&password_hash)
    .execute(&state.db)
    .await?;

    tracing::info!(user_id = %id, "Administrador inicial creado en Server Gatos Garage");

    Ok(Json(UserProfileDto {
        id,
        username,
        full_name: req.full_name.trim().to_string(),
        role: UserRole::Admin,
    }))
}

/// Autentica credenciales y emite un JWT firmado con rol RBAC.
async fn login(
    State(state): State<AppState>,
    Json(req): Json<LoginRequest>,
) -> Result<Json<AuthResponse>, ApiError> {
    let username = req.username.trim().to_lowercase();
    let row: Option<(Uuid, String, String, String, String, bool)> = sqlx::query_as(
        "SELECT id, username, full_name, password_hash, role, is_active FROM users WHERE username = $1",
    )
    .bind(&username)
    .fetch_optional(&state.db)
    .await?;

    let Some((id, uname, full_name, pwd_hash, role_raw, is_active)) = row else {
        return Err(ApiError::Unauthorized);
    };
    if !is_active || !verify_password(&req.password, &pwd_hash) {
        tracing::warn!(user_id = %id, "Intento fallido de inicio de sesión");
        return Err(ApiError::Unauthorized);
    }

    let _ = sqlx::query("UPDATE users SET last_login_at = NOW() WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await;

    let _ = sqlx::query(
        "INSERT INTO security_audit_logs (user_id, event_type, module) VALUES ($1, 'LOGIN_SUCCESS', 'auth')",
    )
    .bind(id)
    .execute(&state.db)
    .await;

    let role = UserRole::from_db(&role_raw);
    let now = Utc::now();
    let exp_duration = Duration::minutes(state.config.jwt_access_exp_minutes);
    let claims = JwtClaims {
        sub: id,
        username: uname.clone(),
        role,
        iat: now.timestamp() as usize,
        exp: (now + exp_duration).timestamp() as usize,
    };

    let access_token = encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(state.config.jwt_secret.as_bytes()),
    )
    .map_err(|e| ApiError::Internal(e.to_string()))?;

    Ok(Json(AuthResponse {
        access_token,
        expires_in_seconds: exp_duration.num_seconds(),
        user: UserProfileDto {
            id,
            username: uname,
            full_name,
            role,
        },
    }))
}

/// Devuelve el perfil de la sesión activa validando el JWT.
async fn me(State(state): State<AppState>, AuthUser(claims): AuthUser) -> Result<Json<UserProfileDto>, ApiError> {
    let row: Option<(Uuid, String, String, String)> = sqlx::query_as(
        "SELECT id, username, full_name, role FROM users WHERE id = $1 AND is_active = TRUE",
    )
    .bind(claims.sub)
    .fetch_optional(&state.db)
    .await?;

    let Some((id, username, full_name, role_raw)) = row else {
        return Err(ApiError::Unauthorized);
    };

    Ok(Json(UserProfileDto {
        id,
        username,
        full_name,
        role: UserRole::from_db(&role_raw),
    }))
}

/// Sub-router de autenticación (`/api/v1/auth/*`).
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/bootstrap", post(bootstrap_first_admin))
        .route("/login", post(login))
        .route("/me", get(me))
}
