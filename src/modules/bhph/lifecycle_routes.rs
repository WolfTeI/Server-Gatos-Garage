use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;

use crate::{
    auth::{require_write, AuthUser},
    error::ApiError,
    models::NoticeConfig,
    state::AppState,
};

use super::queries::load_notice_config;

#[derive(Deserialize, Default)]
pub struct LifecycleNotesPayload {
    pub notes: Option<String>,
}

async fn start_repo(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(deal_id): Path<String>,
    Json(p): Json<LifecycleNotesPayload>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_write(&claims)?;
    let note = p.notes.as_deref().unwrap_or("Orden de embargo/secuestro vehicular iniciada.");
    sqlx::query("UPDATE deals SET status = 'IN_REPO', updated_at = NOW() WHERE deal_id = $1")
        .bind(&deal_id).execute(&state.db).await?;
    sqlx::query("INSERT INTO arrangements (deal_id, status, note, created_by) VALUES ($1, 'REPO_ORDER', $2, $3)")
        .bind(&deal_id).bind(note).bind(claims.sub).execute(&state.db).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn confirm_repo(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(deal_id): Path<String>,
    Json(p): Json<LifecycleNotesPayload>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_write(&claims)?;
    let note = p.notes.as_deref().unwrap_or("Unidad recuperada físicamente. Ingreso al lote asentado.");
    sqlx::query("UPDATE deals SET status = 'REPOSSESSED', due_amount = 0.0, days_past_due = 0, updated_at = NOW() WHERE deal_id = $1")
        .bind(&deal_id).execute(&state.db).await?;
    sqlx::query("INSERT INTO arrangements (deal_id, status, note, created_by) VALUES ($1, 'REPOSSESSED', $2, $3)")
        .bind(&deal_id).bind(note).bind(claims.sub).execute(&state.db).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn abort_repo(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(deal_id): Path<String>,
    Json(p): Json<LifecycleNotesPayload>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_write(&claims)?;
    let dpd: i32 = sqlx::query_scalar("SELECT days_past_due FROM deals WHERE deal_id = $1")
        .bind(&deal_id).fetch_optional(&state.db).await?.unwrap_or(0);
    let st = if dpd > 0 { "DELINQUENT" } else { "ACTIVE" };
    let note = p.notes.as_deref().unwrap_or("Orden de embargo abortada tras acuerdo con el cliente.");
    sqlx::query("UPDATE deals SET status = $1, updated_at = NOW() WHERE deal_id = $2")
        .bind(st).bind(&deal_id).execute(&state.db).await?;
    sqlx::query("INSERT INTO arrangements (deal_id, status, note, created_by) VALUES ($1, 'REPO_ABORTED', $2, $3)")
        .bind(&deal_id).bind(note).bind(claims.sub).execute(&state.db).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn mark_paid_off(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(deal_id): Path<String>,
    Json(p): Json<LifecycleNotesPayload>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_write(&claims)?;
    let note = p.notes.as_deref().unwrap_or("Contrato cancelado por liquidación total (Pay-Off).");
    sqlx::query(
        "UPDATE deals SET status = 'PAID_OFF', total_balance = 0.0, principal_balance = 0.0,
                interest_balance = 0.0, due_amount = 0.0, days_past_due = 0, remaining_payments = 0, updated_at = NOW()
         WHERE deal_id = $1",
    )
    .bind(&deal_id).execute(&state.db).await?;
    sqlx::query("INSERT INTO arrangements (deal_id, status, note, created_by) VALUES ($1, 'PAID_OFF', $2, $3)")
        .bind(&deal_id).bind(note).bind(claims.sub).execute(&state.db).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn mark_charged_off(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(deal_id): Path<String>,
    Json(p): Json<LifecycleNotesPayload>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_write(&claims)?;
    let note = p.notes.as_deref().unwrap_or("Cuenta declarada incobrable (Charge-Off).");
    sqlx::query("UPDATE deals SET status = 'CHARGED_OFF', due_amount = 0.0, days_past_due = 0, updated_at = NOW() WHERE deal_id = $1")
        .bind(&deal_id).execute(&state.db).await?;
    sqlx::query("INSERT INTO arrangements (deal_id, status, note, created_by) VALUES ($1, 'CHARGED_OFF', $2, $3)")
        .bind(&deal_id).bind(note).bind(claims.sub).execute(&state.db).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn mark_cancelled(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(deal_id): Path<String>,
    Json(p): Json<LifecycleNotesPayload>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_write(&claims)?;
    let note = p.notes.as_deref().unwrap_or("Contrato anulado o rescindido (Cancelled).");
    sqlx::query(
        "UPDATE deals SET status = 'CANCELLED', total_balance = 0.0, principal_balance = 0.0,
                interest_balance = 0.0, due_amount = 0.0, days_past_due = 0, remaining_payments = 0, updated_at = NOW()
         WHERE deal_id = $1",
    )
    .bind(&deal_id).execute(&state.db).await?;
    sqlx::query("INSERT INTO arrangements (deal_id, status, note, created_by) VALUES ($1, 'CANCELLED', $2, $3)")
        .bind(&deal_id).bind(note).bind(claims.sub).execute(&state.db).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn reactivate(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(deal_id): Path<String>,
    Json(p): Json<LifecycleNotesPayload>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_write(&claims)?;
    let (dpd, contracted, total): (i32, f64, f64) = sqlx::query_as(
        "SELECT days_past_due, contracted_payment, total_balance FROM deals WHERE deal_id = $1",
    )
    .bind(&deal_id)
    .fetch_optional(&state.db)
    .await?
    .unwrap_or((0, 0.0, 0.0));

    let st = if dpd > 0 { "DELINQUENT" } else { "ACTIVE" };
    if total <= 0.0 && contracted > 0.0 {
        sqlx::query("UPDATE deals SET status = $1, due_amount = $2, total_balance = $2, updated_at = NOW() WHERE deal_id = $3")
            .bind(st).bind(contracted).bind(&deal_id).execute(&state.db).await?;
    } else {
        sqlx::query("UPDATE deals SET status = $1, updated_at = NOW() WHERE deal_id = $2")
            .bind(st).bind(&deal_id).execute(&state.db).await?;
    }
    let note = p.notes.as_deref().unwrap_or("Contrato reactivado a cartera activa.");
    sqlx::query("INSERT INTO arrangements (deal_id, status, note, created_by) VALUES ($1, 'STATUS_REVERTED', $2, $3)")
        .bind(&deal_id).bind(note).bind(claims.sub).execute(&state.db).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn get_notice_cfg(
    State(state): State<AppState>,
    AuthUser(_claims): AuthUser,
) -> Result<Json<NoticeConfig>, ApiError> {
    Ok(Json(load_notice_config(&state.db).await))
}

async fn save_notice_cfg(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Json(cfg): Json<NoticeConfig>,
) -> Result<Json<NoticeConfig>, ApiError> {
    require_write(&claims)?;
    cfg.validate().map_err(ApiError::BadRequest)?;
    let val = serde_json::to_value(&cfg).map_err(|e| ApiError::Internal(e.to_string()))?;
    sqlx::query(
        "INSERT INTO notice_settings (key, value, updated_at) VALUES ('notice_config', $1, NOW())
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = NOW()",
    )
    .bind(val)
    .execute(&state.db)
    .await?;
    Ok(Json(load_notice_config(&state.db).await))
}

async fn reset_notice_cfg(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
) -> Result<Json<NoticeConfig>, ApiError> {
    require_write(&claims)?;
    sqlx::query("DELETE FROM notice_settings WHERE key = 'notice_config'")
        .execute(&state.db)
        .await?;
    Ok(Json(NoticeConfig::default()))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/deals/{id}/start-repo", post(start_repo))
        .route("/deals/{id}/confirm-repo", post(confirm_repo))
        .route("/deals/{id}/abort-repo", post(abort_repo))
        .route("/deals/{id}/paid-off", post(mark_paid_off))
        .route("/deals/{id}/charged-off", post(mark_charged_off))
        .route("/deals/{id}/cancelled", post(mark_cancelled))
        .route("/deals/{id}/reactivate", post(reactivate))
        .route("/notice-config", get(get_notice_cfg).put(save_notice_cfg))
        .route("/notice-config/reset", post(reset_notice_cfg))
}
