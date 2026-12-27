use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum::{
    extract::{FromRequestParts, Path, State},
    http::{header::AUTHORIZATION, request::Parts},
    routing::{get, patch, post},
    Json, Router,
};
use chrono::{DateTime, Duration, Utc};
use jsonwebtoken::{decode, encode, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{error::ApiError, state::AppState};

/// Roles corporativos del ecosistema Gato's Garage / Ferni's Garage (OWASP A01).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UserRole {
    Admin,
    Operator,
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

    /// Verifica si el rol puede modificar datos operativos (Admin u Operator).
    pub fn can_write_operations(&self) -> bool {
        matches!(self, UserRole::Admin | UserRole::Operator)
    }

    /// Verifica si el rol tiene privilegios de administración del sistema.
    pub fn is_admin(&self) -> bool {
        matches!(self, UserRole::Admin)
    }
}

/// Claims firmados dentro del JWT.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JwtClaims {
    pub sub: Uuid,
    pub username: String,
    pub role: UserRole,
    #[serde(default)]
    pub is_tech: bool,
    pub exp: usize,
    pub iat: usize,
}

/// Extractor de usuario autenticado para proteger rutas en Axum.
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

        let token = auth_header.strip_prefix("Bearer ").ok_or(ApiError::Unauthorized)?;

        let decoded = decode::<JwtClaims>(
            token,
            &DecodingKey::from_secret(state.config.jwt_secret.as_bytes()),
            &Validation::default(),
        )
        .map_err(|_| ApiError::Unauthorized)?;

        Ok(AuthUser(decoded.claims))
    }
}

/// Exige permiso de escritura operativa (`admin` u `operator`); rechaza `accountant`.
pub fn require_write(claims: &JwtClaims) -> Result<(), ApiError> {
    if claims.role.can_write_operations() {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

/// Exige que el usuario sea `admin` y además tenga la flag de Técnico (`is_tech = true`).
pub fn require_tech_admin(claims: &JwtClaims) -> Result<(), ApiError> {
    if claims.role.is_admin() && claims.is_tech {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

pub fn hash_password(plain: &str) -> Result<String, ApiError> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(plain.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| ApiError::Internal(e.to_string()))
}

pub fn verify_password(plain: &str, hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(hash) else { return false };
    Argon2::default().verify_password(plain.as_bytes(), &parsed).is_ok()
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

#[derive(Deserialize)]
pub struct CreateUserRequest {
    pub username: String,
    pub full_name: String,
    pub password: String,
    pub role: UserRole,
    #[serde(default)]
    pub is_tech: bool,
}

#[derive(Deserialize)]
pub struct UpdateUserRequest {
    pub full_name: Option<String>,
    pub role: Option<UserRole>,
    pub is_active: Option<bool>,
    pub is_tech: Option<bool>,
    pub new_password: Option<String>,
}

#[derive(Deserialize)]
pub struct ChangeOwnPasswordRequest {
    pub current_password: String,
    pub new_password: String,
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
    pub is_active: bool,
    pub is_tech: bool,
    pub must_change_password: bool,
    pub last_login_at: Option<DateTime<Utc>>,
}

/// Estado público para saber si el servidor requiere bootstrap inicial.
#[derive(Serialize)]
pub struct BootstrapStatusDto {
    pub initialized: bool,
}

async fn bootstrap_status(State(state): State<AppState>) -> Result<Json<BootstrapStatusDto>, ApiError> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&state.db)
        .await?;
    Ok(Json(BootstrapStatusDto { initialized: count > 0 }))
}

async fn bootstrap_first_admin(
    State(state): State<AppState>,
    Json(req): Json<BootstrapAdminRequest>,
) -> Result<Json<UserProfileDto>, ApiError> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users").fetch_one(&state.db).await?;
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
        "INSERT INTO users (id, username, full_name, password_hash, role, is_tech, must_change_password)
         VALUES ($1, $2, $3, $4, 'admin', TRUE, FALSE)",
    )
    .bind(id)
    .bind(&username)
    .bind(req.full_name.trim())
    .bind(&password_hash)
    .execute(&state.db)
    .await?;

    Ok(Json(UserProfileDto {
        id,
        username,
        full_name: req.full_name.trim().to_string(),
        role: UserRole::Admin,
        is_active: true,
        is_tech: true,
        must_change_password: false,
        last_login_at: None,
    }))
}

async fn login(
    State(state): State<AppState>,
    Json(req): Json<LoginRequest>,
) -> Result<Json<AuthResponse>, ApiError> {
    let username = req.username.trim().to_lowercase();
    let row: Option<(Uuid, String, String, String, String, bool, bool, bool, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT id, username, full_name, password_hash, role, is_active, is_tech, must_change_password, last_login_at
         FROM users WHERE username = $1",
    )
    .bind(&username)
    .fetch_optional(&state.db)
    .await?;

    let Some((id, uname, full_name, pwd_hash, role_raw, is_active, is_tech, must_change_password, last_login_at)) = row else {
        return Err(ApiError::Unauthorized);
    };
    if !is_active || !verify_password(&req.password, &pwd_hash) {
        return Err(ApiError::Unauthorized);
    }

    let _ = sqlx::query("UPDATE users SET last_login_at = NOW() WHERE id = $1").bind(id).execute(&state.db).await;
    let _ = sqlx::query("INSERT INTO security_audit_logs (user_id, event_type, module) VALUES ($1, 'LOGIN_SUCCESS', 'auth')")
        .bind(id)
        .execute(&state.db)
        .await;

    let role = UserRole::from_db(&role_raw);
    let now = Utc::now();
    let exp_duration = Duration::hours(state.config.jwt_refresh_exp_days.clamp(1, 7) * 2).min(Duration::minutes(state.config.jwt_access_exp_minutes));
    let claims = JwtClaims {
        sub: id,
        username: uname.clone(),
        role,
        is_tech,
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
            is_active,
            is_tech,
            must_change_password,
            last_login_at,
        },
    }))
}

async fn me(State(state): State<AppState>, AuthUser(claims): AuthUser) -> Result<Json<UserProfileDto>, ApiError> {
    let row: Option<(Uuid, String, String, String, bool, bool, bool, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT id, username, full_name, role, is_active, is_tech, must_change_password, last_login_at
         FROM users WHERE id = $1 AND is_active = TRUE",
    )
    .bind(claims.sub)
    .fetch_optional(&state.db)
    .await?;

    let Some((id, username, full_name, role_raw, is_active, is_tech, must_change_password, last_login_at)) = row else {
        return Err(ApiError::Unauthorized);
    };

    Ok(Json(UserProfileDto {
        id,
        username,
        full_name,
        role: UserRole::from_db(&role_raw),
        is_active,
        is_tech,
        must_change_password,
        last_login_at,
    }))
}

async fn change_own_password(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Json(req): Json<ChangeOwnPasswordRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if req.new_password.len() < 8 {
        return Err(ApiError::BadRequest("La nueva contraseña debe tener al menos 8 caracteres.".to_string()));
    }
    let current_hash: Option<String> = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1")
        .bind(claims.sub)
        .fetch_optional(&state.db)
        .await?;
    let Some(hash) = current_hash else { return Err(ApiError::Unauthorized) };
    if !verify_password(&req.current_password, &hash) {
        return Err(ApiError::BadRequest("La contraseña actual es incorrecta.".to_string()));
    }
    let new_hash = hash_password(&req.new_password)?;
    sqlx::query("UPDATE users SET password_hash = $1, must_change_password = FALSE, updated_at = NOW() WHERE id = $2")
        .bind(new_hash)
        .bind(claims.sub)
        .execute(&state.db)
        .await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn list_users(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
) -> Result<Json<Vec<UserProfileDto>>, ApiError> {
    require_tech_admin(&claims)?;
    let rows: Vec<(Uuid, String, String, String, bool, bool, bool, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT id, username, full_name, role, is_active, is_tech, must_change_password, last_login_at
         FROM users ORDER BY created_at ASC",
    )
    .fetch_all(&state.db)
    .await?;

    Ok(Json(
        rows.into_iter()
            .map(|(id, username, full_name, role_raw, is_active, is_tech, must_change_password, last_login_at)| UserProfileDto {
                id,
                username,
                full_name,
                role: UserRole::from_db(&role_raw),
                is_active,
                is_tech,
                must_change_password,
                last_login_at,
            })
            .collect(),
    ))
}

async fn create_user(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Json(req): Json<CreateUserRequest>,
) -> Result<Json<UserProfileDto>, ApiError> {
    require_tech_admin(&claims)?;
    if req.username.trim().len() < 3 || req.password.len() < 8 {
        return Err(ApiError::BadRequest(
            "El usuario requiere mínimo 3 caracteres y la contraseña mínimo 8.".to_string(),
        ));
    }
    let id = Uuid::new_v4();
    let username = req.username.trim().to_lowercase();
    let pwd_hash = hash_password(&req.password)?;

    sqlx::query(
        "INSERT INTO users (id, username, full_name, password_hash, role, is_tech, must_change_password)
         VALUES ($1, $2, $3, $4, $5, $6, TRUE)",
    )
    .bind(id)
    .bind(&username)
    .bind(req.full_name.trim())
    .bind(&pwd_hash)
    .bind(req.role.as_str())
    .bind(req.is_tech)
    .execute(&state.db)
    .await
    .map_err(|_| ApiError::BadRequest("Ese nombre de usuario ya existe.".to_string()))?;

    Ok(Json(UserProfileDto {
        id,
        username,
        full_name: req.full_name.trim().to_string(),
        role: req.role,
        is_active: true,
        is_tech: req.is_tech,
        must_change_password: true,
        last_login_at: None,
    }))
}

async fn update_user(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(target_id): Path<Uuid>,
    Json(req): Json<UpdateUserRequest>,
) -> Result<Json<UserProfileDto>, ApiError> {
    require_tech_admin(&claims)?;
    if let Some(ref name) = req.full_name {
        sqlx::query("UPDATE users SET full_name = $1, updated_at = NOW() WHERE id = $2")
            .bind(name.trim())
            .bind(target_id)
            .execute(&state.db)
            .await?;
    }
    if let Some(role) = req.role {
        sqlx::query("UPDATE users SET role = $1, updated_at = NOW() WHERE id = $2")
            .bind(role.as_str())
            .bind(target_id)
            .execute(&state.db)
            .await?;
    }
    if let Some(is_tech) = req.is_tech {
        if target_id == claims.sub && !is_tech {
            return Err(ApiError::BadRequest("No podés quitarte tu propio permiso de técnico.".to_string()));
        }
        sqlx::query("UPDATE users SET is_tech = $1, updated_at = NOW() WHERE id = $2")
            .bind(is_tech)
            .bind(target_id)
            .execute(&state.db)
            .await?;
    }
    if let Some(active) = req.is_active {
        if target_id == claims.sub && !active {
            return Err(ApiError::BadRequest("No podés desactivar tu propio usuario administrador.".to_string()));
        }
        sqlx::query("UPDATE users SET is_active = $1, updated_at = NOW() WHERE id = $2")
            .bind(active)
            .bind(target_id)
            .execute(&state.db)
            .await?;
    }
    if let Some(ref pwd) = req.new_password {
        if pwd.len() < 8 {
            return Err(ApiError::BadRequest("La contraseña debe tener al menos 8 caracteres.".to_string()));
        }
        let h = hash_password(pwd)?;
        sqlx::query("UPDATE users SET password_hash = $1, must_change_password = TRUE, updated_at = NOW() WHERE id = $2")
            .bind(h)
            .bind(target_id)
            .execute(&state.db)
            .await?;
    }

    let row: Option<(Uuid, String, String, String, bool, bool, bool, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT id, username, full_name, role, is_active, is_tech, must_change_password, last_login_at
         FROM users WHERE id = $1",
    )
    .bind(target_id)
    .fetch_optional(&state.db)
    .await?;

    let Some((id, username, full_name, role_raw, is_active, is_tech, must_change_password, last_login_at)) = row else {
        return Err(ApiError::NotFound("Usuario no encontrado.".to_string()));
    };

    Ok(Json(UserProfileDto {
        id,
        username,
        full_name,
        role: UserRole::from_db(&role_raw),
        is_active,
        is_tech,
        must_change_password,
        last_login_at,
    }))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/status", get(bootstrap_status))
        .route("/bootstrap", post(bootstrap_first_admin))
        .route("/login", post(login))
        .route("/me", get(me))
        .route("/change-password", post(change_own_password))
        .route("/users", get(list_users).post(create_user))
        .route("/users/{id}", patch(update_user))
}
