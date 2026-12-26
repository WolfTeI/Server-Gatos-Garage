use axum::{extract::State, routing::{get, put}, Json, Router};
use serde::{Deserialize, Serialize};

use crate::{auth::AuthUser, error::ApiError, state::AppState};

/// Resumen ligero de contrato BHPH servido por PostgreSQL para Desktop y PWA Móvil.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct DealSummaryRow {
    pub deal_id: String,
    pub buyer_name: String,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub vehicle_desc: String,
    pub stock_no: Option<String>,
    pub vin: Option<String>,
    pub deal_date: String,
    pub principal_balance: f64,
    pub interest_balance: f64,
    pub total_balance: f64,
    pub contracted_payment: f64,
    pub due_amount: f64,
    pub next_due_date: String,
    pub days_past_due: i32,
    pub remaining_payments: i32,
    pub down_payment_balance: f64,
    pub status: String,
    pub insurance_company: Option<String>,
    pub insurance_policy_no: Option<String>,
    pub insurance_due_date: Option<String>,
    pub insurance_status: Option<String>,
    pub payment_frequency: Option<String>,
    pub whatsapp_group_url: Option<String>,
}

/// Configuración de las 5 etapas de Notices compartida entre Desktop y PWA.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NoticeConfigDto {
    pub first_day: i32,
    pub second_day: i32,
    pub third_day: i32,
    pub post_third_day: i32,
    pub final_day: i32,
    pub grace_tier_a: i32,
    pub grace_tier_b: i32,
    pub grace_tier_c: i32,
    pub first_template: String,
    pub second_template: String,
    pub third_template: String,
    pub post_third_template: String,
    pub final_template: String,
}

impl Default for NoticeConfigDto {
    fn default() -> Self {
        Self {
            first_day: 1,
            second_day: 3,
            third_day: 5,
            post_third_day: 8,
            final_day: 15,
            grace_tier_a: 0,
            grace_tier_b: 0,
            grace_tier_c: 0,
            first_template: "‼️ First Notice ‼️\nGood morning,\nWe would like to remind you that your {{frequency}} payment of {{amount}}, due on {{due_date}}, remains outstanding.\nPlease note that payments made via Payment Link are subject to a 3% processing fee, so keep this in mind when making your payment.\nOnce your payment has been processed, please share your confirmation here.\nIf you have any questions, please don't hesitate to contact us. Thank you.".to_string(),
            second_template: "‼️ Second Notice ‼️\nGood morning,\nWe would like to remind you that the following amounts remain outstanding:\n•\t{{amount}} — {{account_desc}}\nTotal outstanding balance: {{amount}}\nPlease note that payments made via Payment Link are subject to a 3% processing fee, so keep this in mind when making your payment.\nOnce your payment has been processed, please share your confirmation here.\nIf you have any questions, please don't hesitate to contact us. Thank you.".to_string(),
            third_template: "‼️ Third Notice ‼️\nGood morning,\nWe would like to remind you that the following amounts remain outstanding:\n•\t{{amount}} — {{account_desc}}\nTotal outstanding balance: {{amount}}\nFailure to regularize your account constitutes a breach of your contract.\nPlease provide the exact date on which you will be making your payment.\nPlease note that payments made via Payment Link are subject to a 3% processing fee, so keep this in mind when making your payment.\nIf you have any questions, please don't hesitate to contact us. Thank you.".to_string(),
            post_third_template: "Good morning,\nDespite multiple notices regarding your outstanding balance, we have not received your payment.\nPlease be advised that the following amounts remain outstanding:\n•\t{{amount}} — {{account_desc}}\nTotal outstanding balance: {{amount}}\nFailure to regularize your account constitutes a breach of your contract.\nPlease provide the exact date on which you will be making your payment.\nIf you have any questions, please don't hesitate to contact us. Thank you.".to_string(),
            final_template: "‼️ Final Notice ‼️\nGood morning,\nThis is our final notice regarding your outstanding balance:\n•\t{{amount}} — {{account_desc}}\nTotal outstanding balance: {{amount}}\nIf payment is not received immediately, we will be forced to take further action in accordance with your contract.\nPlease contact us today to regularize your account.\nThank you.".to_string(),
        }
    }
}

/// Lista todos los contratos BHPH (accesible para Admin, Operator y Accountant).
async fn list_deals(
    State(state): State<AppState>,
    AuthUser(_claims): AuthUser,
) -> Result<Json<Vec<DealSummaryRow>>, ApiError> {
    let rows = sqlx::query_as::<_, DealSummaryRow>(
        "SELECT deal_id, buyer_name, phone, email, vehicle_desc, stock_no, vin,
                deal_date, principal_balance, interest_balance, total_balance,
                contracted_payment, due_amount, next_due_date, days_past_due,
                remaining_payments, down_payment_balance, status,
                insurance_company, insurance_policy_no, insurance_due_date,
                insurance_status, payment_frequency, whatsapp_group_url
         FROM deals
         ORDER BY days_past_due DESC, deal_id ASC",
    )
    .fetch_all(&state.db)
    .await?;

    Ok(Json(rows))
}

/// Obtiene la configuración activa de Notices desde PostgreSQL.
async fn get_notice_config(
    State(state): State<AppState>,
    AuthUser(_claims): AuthUser,
) -> Result<Json<NoticeConfigDto>, ApiError> {
    let val: Option<serde_json::Value> = sqlx::query_scalar(
        "SELECT value FROM notice_settings WHERE key = 'notice_config'",
    )
    .fetch_optional(&state.db)
    .await?;

    let cfg = val
        .and_then(|v| serde_json::from_value::<NoticeConfigDto>(v).ok())
        .unwrap_or_default();

    Ok(Json(cfg))
}

/// Guarda la configuración de Notices (restringido a roles con permiso de escritura: Admin u Operator).
async fn update_notice_config(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Json(cfg): Json<NoticeConfigDto>,
) -> Result<Json<NoticeConfigDto>, ApiError> {
    if !claims.role.can_write_operations() {
        return Err(ApiError::Forbidden);
    }
    let days = [cfg.first_day, cfg.second_day, cfg.third_day, cfg.post_third_day, cfg.final_day];
    if days.iter().any(|d| *d < 1 || *d > 365) || days.windows(2).any(|w| w[0] >= w[1]) {
        return Err(ApiError::BadRequest(
            "Los días de cada Notice deben estar entre 1 y 365 en orden estrictamente creciente.".to_string(),
        ));
    }

    let json_val = serde_json::to_value(&cfg).map_err(|e| ApiError::Internal(e.to_string()))?;
    sqlx::query(
        "INSERT INTO notice_settings (key, value, updated_at) VALUES ('notice_config', $1, NOW())
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = NOW()",
    )
    .bind(json_val)
    .execute(&state.db)
    .await?;

    Ok(Json(cfg))
}

/// Sub-router del módulo BHPH (`/api/v1/bhph/*`).
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/deals", get(list_deals))
        .route("/notice-config", get(get_notice_config).put(update_notice_config))
}
