use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::Deserialize;
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    auth::{require_write, AuthUser},
    domain::{
        deal_service::{format_us_date, load_receipt_as_data_url, save_receipt_image},
        payment_waterfall::{
            calculate_payment_waterfall, detect_cadence_days, frequency_to_cadence_days,
        },
    },
    error::ApiError,
    models::{OfficialReceiptDto, Payment, PaymentNotice},
    state::AppState,
};

pub const DEALERSHIP_NAME: &str = "Gato's Garage LLC / Ferni's Garage";
pub const DEALERSHIP_ADDRESS: &str = "4650 SW 51st St STE 713, Davie, FL 33314";
pub const DEALERSHIP_PHONE: &str = "(754) 209-5840";

#[derive(Deserialize, Default)]
pub struct RevertPaymentPayload {
    pub reason: Option<String>,
}

/// Aplica un pago en PostgreSQL bajo transacción ACID replicando 1:1 la cascada PUP + Waterfall + contracargo ACH.
pub async fn apply_payment_pg(
    db: &PgPool,
    payment: &Payment,
    user_id: Option<Uuid>,
) -> Result<i64, ApiError> {
    let mut tx = db.begin().await?;

    if payment.deal_id == "SALES" {
        sqlx::query(
            "INSERT INTO deals (deal_id, buyer_name, status, deal_date, next_due_date, contracted_payment, total_balance, principal_balance, due_amount, days_past_due, remaining_payments, vehicle_desc)
             VALUES ('SALES', 'VENTAS EXTERNAS / SALES (FINANCIERAS)', 'ACTIVE', '2026-01-01', '2099-12-31', 0.0, 0.0, 0.0, 0.0, 0, 0, 'CUENTA CONTABLE DE VENTAS')
             ON CONFLICT (deal_id) DO NOTHING",
        )
        .execute(&mut *tx)
        .await?;
    }

    let payment_id: i64 = sqlx::query_scalar(
        "INSERT INTO payments (deal_id, bank_transaction_id, payment_date, amount, payment_method, reference, payer_name, receipt_issued, created_by)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9) RETURNING id",
    )
    .bind(&payment.deal_id)
    .bind(payment.bank_transaction_id)
    .bind(&payment.payment_date)
    .bind(payment.amount)
    .bind(&payment.payment_method)
    .bind(&payment.reference)
    .bind(&payment.payer_name)
    .bind(payment.receipt_issued)
    .bind(user_id)
    .fetch_one(&mut *tx)
    .await?;

    if let Some(bt_id) = payment.bank_transaction_id {
        sqlx::query("UPDATE bank_transactions SET status = 'Applied', matched_deal_id = $1 WHERE id = $2")
            .bind(&payment.deal_id)
            .bind(bt_id)
            .execute(&mut *tx)
            .await?;
    }

    if payment.deal_id == "SALES" {
        tx.commit().await?;
        return Ok(payment_id);
    }

    let unpaid_pups: Vec<(i64, f64, f64)> = sqlx::query_as(
        "SELECT id, amount, tag_amount FROM pup_installments WHERE deal_id = $1 AND is_paid = FALSE ORDER BY sequence_num ASC",
    )
    .bind(&payment.deal_id)
    .fetch_all(&mut *tx)
    .await?;

    let mut rem_payment = payment.amount;
    for (pid, amt, tag) in unpaid_pups {
        let tot = amt + tag;
        if rem_payment >= tot && rem_payment > 0.0 {
            rem_payment -= tot;
            sqlx::query("UPDATE pup_installments SET is_paid = TRUE, paid_date = $1 WHERE id = $2")
                .bind(&payment.payment_date)
                .bind(pid)
                .execute(&mut *tx)
                .await?;
        }
    }

    let deal_row: Option<(f64, f64, f64, i32, i32, f64, String, String, Option<String>)> = sqlx::query_as(
        "SELECT due_amount, total_balance, principal_balance, days_past_due, remaining_payments,
                contracted_payment, next_due_date, deal_date, payment_frequency
         FROM deals WHERE deal_id = $1",
    )
    .bind(&payment.deal_id)
    .fetch_optional(&mut *tx)
    .await?;

    if let Some((curr_due, total_bal, principal_bal, days_pd, rem_pmts, contracted_pmt, next_due, deal_date, freq)) = deal_row {
        let cadence = match freq.as_deref() {
            Some(f) => frequency_to_cadence_days(Some(f)),
            None => detect_cadence_days(&deal_date, &next_due),
        };

        if payment.amount < 0.0 {
            let abs_amt = payment.amount.abs();
            let new_total = total_bal + abs_amt;
            let new_principal = principal_bal + abs_amt;
            let new_due = curr_due + abs_amt;
            let (new_rem, new_next_due) = if contracted_pmt > 0.0 && abs_amt >= contracted_pmt * 0.95 {
                let prev = NaiveDate::parse_from_str(&next_due, "%Y-%m-%d")
                    .map(|nd| (nd - Duration::days(cadence as i64)).format("%Y-%m-%d").to_string())
                    .unwrap_or_else(|_| next_due.clone());
                (rem_pmts + 1, prev)
            } else {
                (rem_pmts, next_due.clone())
            };
            let today = Utc::now().date_naive();
            let dpd = NaiveDate::parse_from_str(&new_next_due, "%Y-%m-%d")
                .map(|nd| if new_due > 0.001 && nd < today { (today - nd).num_days().max(0) as i32 } else { 0 })
                .unwrap_or(days_pd);
            let st = if dpd > 0 { "DELINQUENT" } else { "ACTIVE" };

            sqlx::query(
                "UPDATE deals SET due_amount=$1, total_balance=$2, principal_balance=$3, days_past_due=$4,
                        status=$5, remaining_payments=$6, next_due_date=$7, updated_at=NOW() WHERE deal_id=$8",
            )
            .bind(new_due).bind(new_total).bind(new_principal).bind(dpd)
            .bind(st).bind(new_rem).bind(&new_next_due).bind(&payment.deal_id)
            .execute(&mut *tx).await?;

            let note = format!("Retorno bancario ACH / Débito de -${:.2} (Ref: {}). Saldo restaurado a ${:.2}.", abs_amt, payment.reference, new_total);
            sqlx::query("INSERT INTO arrangements (deal_id, status, note, created_by) VALUES ($1, 'ACH_RETURN', $2, $3)")
                .bind(&payment.deal_id).bind(note).bind(user_id).execute(&mut *tx).await?;
        } else {
            let wf = calculate_payment_waterfall(
                payment.amount,
                contracted_pmt,
                curr_due,
                total_bal,
                days_pd,
                rem_pmts,
                &next_due,
                cadence,
            );
            let new_total = (total_bal - payment.amount).max(0.0);
            let new_principal = (principal_bal - payment.amount).max(0.0);
            let actual_next_due = if wf.new_status == "PAID_OFF" {
                wf.new_next_due_date
            } else {
                let next_pup: Option<String> = sqlx::query_scalar(
                    "SELECT due_date FROM pup_installments WHERE deal_id = $1 AND is_paid = FALSE ORDER BY sequence_num ASC LIMIT 1",
                )
                .bind(&payment.deal_id)
                .fetch_optional(&mut *tx)
                .await?;
                next_pup.unwrap_or(wf.new_next_due_date)
            };

            sqlx::query(
                "UPDATE deals SET due_amount=$1, total_balance=$2, principal_balance=$3, days_past_due=$4,
                        status=$5, remaining_payments=$6, next_due_date=$7, updated_at=NOW() WHERE deal_id=$8",
            )
            .bind(wf.new_due_amount).bind(new_total).bind(new_principal).bind(wf.new_days_past_due)
            .bind(&wf.new_status).bind(wf.new_remaining_payments).bind(&actual_next_due).bind(&payment.deal_id)
            .execute(&mut *tx).await?;

            if let Some(note) = wf.audit_note {
                let st = if wf.new_status == "PAID_OFF" { "PAID_OFF" } else { "CREDIT_APPLIED" };
                sqlx::query("INSERT INTO arrangements (deal_id, status, note, created_by) VALUES ($1, $2, $3, $4)")
                    .bind(&payment.deal_id).bind(st).bind(note).bind(user_id).execute(&mut *tx).await?;
            }
        }
    }

    tx.commit().await?;
    Ok(payment_id)
}

/// Revierte un pago individual por `payment_id` restaurando saldos, PUP, transacción bancaria y aviso vinculado.
pub async fn revert_payment_by_id_pg(
    db: &PgPool,
    payment_id: i64,
    reason: Option<&str>,
    user_id: Option<Uuid>,
) -> Result<(), ApiError> {
    let mut tx = db.begin().await?;
    let p_row: Option<(String, f64, Option<i64>, String)> = sqlx::query_as(
        "SELECT deal_id, amount, bank_transaction_id, payment_date FROM payments WHERE id = $1",
    )
    .bind(payment_id)
    .fetch_optional(&mut *tx)
    .await?;

    if let Some((deal_id, amount, bank_tx_id, payment_date)) = p_row {
        if deal_id != "SALES" {
            let d_info: Option<(f64, f64, f64, i32, i32, f64, String, String, Option<String>)> = sqlx::query_as(
                "SELECT due_amount, total_balance, principal_balance, days_past_due, remaining_payments,
                        contracted_payment, next_due_date, deal_date, payment_frequency
                 FROM deals WHERE deal_id = $1",
            )
            .bind(&deal_id)
            .fetch_optional(&mut *tx)
            .await?;

            if let Some((curr_due, total_bal, principal_bal, days_pd, rem_pmts, contracted_pmt, next_due, deal_date, freq)) = d_info {
                let new_total = total_bal + amount;
                let new_principal = principal_bal + amount;
                let new_due = curr_due + amount;
                let cadence = match freq.as_deref() {
                    Some(f) => frequency_to_cadence_days(Some(f)),
                    None => detect_cadence_days(&deal_date, &next_due),
                };
                let (new_rem, new_next_due) = if contracted_pmt > 0.0 && amount >= contracted_pmt * 0.95 {
                    let prev = NaiveDate::parse_from_str(&next_due, "%Y-%m-%d")
                        .map(|nd| (nd - Duration::days(cadence as i64)).format("%Y-%m-%d").to_string())
                        .unwrap_or_else(|_| next_due.clone());
                    (rem_pmts + 1, prev)
                } else {
                    (rem_pmts, next_due.clone())
                };
                let today = Utc::now().date_naive();
                let dpd = NaiveDate::parse_from_str(&new_next_due, "%Y-%m-%d")
                    .map(|nd| if new_due > 0.001 { (today - nd).num_days().max(0) as i32 } else { 0 })
                    .unwrap_or(days_pd);
                let st = if dpd > 0 { "DELINQUENT" } else { "ACTIVE" };

                sqlx::query(
                    "UPDATE deals SET total_balance=$1, principal_balance=$2, due_amount=$3,
                            remaining_payments=$4, next_due_date=$5, days_past_due=$6, status=$7, updated_at=NOW()
                     WHERE deal_id=$8",
                )
                .bind(new_total).bind(new_principal).bind(new_due).bind(new_rem)
                .bind(&new_next_due).bind(dpd).bind(st).bind(&deal_id)
                .execute(&mut *tx).await?;
            }

            sqlx::query("UPDATE pup_installments SET is_paid = FALSE, paid_date = NULL WHERE deal_id = $1 AND paid_date = $2")
                .bind(&deal_id).bind(&payment_date).execute(&mut *tx).await?;

            let note = match reason {
                Some(r) if !r.trim().is_empty() => format!("Pago de ${:.2} revertido por: {}", amount, r.trim()),
                _ => format!("Pago de ${:.2} revertido contablemente", amount),
            };
            sqlx::query("INSERT INTO arrangements (deal_id, status, note, created_by) VALUES ($1, 'ACH_RETURN', $2, $3)")
                .bind(&deal_id).bind(note).bind(user_id).execute(&mut *tx).await?;
        }

        if let Some(bt_id) = bank_tx_id {
            sqlx::query("UPDATE bank_transactions SET status = 'Unmatched', matched_deal_id = NULL WHERE id = $1")
                .bind(bt_id).execute(&mut *tx).await?;
        }
        sqlx::query("UPDATE payment_notices SET status = 'Pending', payment_id = NULL WHERE payment_id = $1")
            .bind(payment_id).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM payments WHERE id = $1")
            .bind(payment_id).execute(&mut *tx).await?;
    }

    tx.commit().await?;
    Ok(())
}

async fn record_manual(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Json(payment): Json<Payment>,
) -> Result<Json<i64>, ApiError> {
    require_write(&claims)?;
    let id = apply_payment_pg(&state.db, &payment, Some(claims.sub)).await?;
    Ok(Json(id))
}

async fn get_by_deal(
    State(state): State<AppState>,
    AuthUser(_claims): AuthUser,
    Path(deal_id): Path<String>,
) -> Result<Json<Vec<Payment>>, ApiError> {
    let rows: Vec<(i64, String, Option<i64>, String, f64, String, String, String, bool, DateTime<Utc>)> =
        sqlx::query_as(
            "SELECT id, deal_id, bank_transaction_id, payment_date, amount, payment_method, reference, payer_name, receipt_issued, created_at
             FROM payments WHERE deal_id = $1 ORDER BY payment_date DESC, id DESC",
        )
        .bind(&deal_id)
        .fetch_all(&state.db)
        .await?;

    Ok(Json(
        rows.into_iter()
            .map(|r| Payment {
                id: Some(r.0),
                deal_id: r.1,
                bank_transaction_id: r.2,
                payment_date: r.3,
                amount: r.4,
                payment_method: r.5,
                reference: r.6,
                payer_name: r.7,
                receipt_issued: r.8,
                created_at: Some(r.9.to_rfc3339()),
            })
            .collect(),
    ))
}

async fn revert_payment(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(payment_id): Path<i64>,
    Json(p): Json<RevertPaymentPayload>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_write(&claims)?;
    revert_payment_by_id_pg(&state.db, payment_id, p.reason.as_deref(), Some(claims.sub)).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn generate_receipt(
    State(state): State<AppState>,
    AuthUser(_claims): AuthUser,
    Path(payment_id): Path<i64>,
) -> Result<Json<OfficialReceiptDto>, ApiError> {
    let row: Option<(i64, String, String, f64, String, String, String, String, Option<String>, f64, String, f64)> =
        sqlx::query_as(
            "SELECT p.id, p.deal_id, p.payment_date, p.amount, p.payment_method, p.reference,
                    d.buyer_name, d.vehicle_desc, d.vin, d.total_balance, d.next_due_date, d.due_amount
             FROM payments p JOIN deals d ON p.deal_id = d.deal_id WHERE p.id = $1",
        )
        .bind(payment_id)
        .fetch_optional(&state.db)
        .await?;

    let Some(r) = row else {
        return Err(ApiError::NotFound("Pago no encontrado.".to_string()));
    };
    let _ = sqlx::query("UPDATE payments SET receipt_issued = TRUE WHERE id = $1")
        .bind(payment_id)
        .execute(&state.db)
        .await;

    let status_message = if r.11 <= 0.0 {
        "Account is up to date. Thank you for your payment!".to_string()
    } else {
        format!("Pending balance due: ${:.2}", r.11)
    };

    Ok(Json(OfficialReceiptDto {
        receipt_number: format!("REC-{:06}", r.0),
        dealership_name: DEALERSHIP_NAME.to_string(),
        dealership_address: DEALERSHIP_ADDRESS.to_string(),
        dealership_phone: DEALERSHIP_PHONE.to_string(),
        receipt_date: format_us_date(&r.2),
        deal_id: r.1,
        customer_name: r.6,
        vehicle_info: r.7,
        vin: r.8.unwrap_or_else(|| "N/A".to_string()),
        amount_paid: r.3,
        payment_method: r.4,
        reference_code: r.5,
        remaining_balance: r.9,
        next_payment_due_date: format_us_date(&r.10),
        next_payment_due_amount: r.11,
        status_message,
    }))
}

pub async fn fetch_notices_pg(state: &AppState, only_pending: bool) -> Result<Vec<PaymentNotice>, ApiError> {
    let sql = if only_pending {
        "SELECT n.id, n.deal_id, n.amount, n.channel, n.payer_name, n.reference_note, n.notice_date,
                n.image_data, n.status, n.matched_bank_tx_id, n.payment_id, n.created_at, d.buyer_name, d.vehicle_desc
         FROM payment_notices n LEFT JOIN deals d ON n.deal_id = d.deal_id
         WHERE n.status IN ('Pending', 'InTransit') ORDER BY n.id DESC"
    } else {
        "SELECT n.id, n.deal_id, n.amount, n.channel, n.payer_name, n.reference_note, n.notice_date,
                n.image_data, n.status, n.matched_bank_tx_id, n.payment_id, n.created_at, d.buyer_name, d.vehicle_desc
         FROM payment_notices n LEFT JOIN deals d ON n.deal_id = d.deal_id ORDER BY n.id DESC"
    };

    let rows: Vec<(
        i64, String, f64, String, Option<String>, Option<String>, String,
        Option<String>, String, Option<i64>, Option<i64>, DateTime<Utc>, Option<String>, Option<String>,
    )> = sqlx::query_as(sql).fetch_all(&state.db).await?;

    Ok(rows
        .into_iter()
        .map(|r| PaymentNotice {
            id: Some(r.0),
            deal_id: r.1,
            amount: r.2,
            channel: r.3,
            payer_name: r.4,
            reference_note: r.5,
            notice_date: r.6,
            image_data: r.7.and_then(|f| load_receipt_as_data_url(&state.config.media_storage_dir, &f)),
            status: r.8,
            matched_bank_tx_id: r.9,
            payment_id: r.10,
            created_at: Some(r.11.to_rfc3339()),
            buyer_name: r.12,
            vehicle_desc: r.13,
        })
        .collect())
}

async fn list_notices(
    State(state): State<AppState>,
    AuthUser(_claims): AuthUser,
) -> Result<Json<Vec<PaymentNotice>>, ApiError> {
    Ok(Json(fetch_notices_pg(&state, false).await?))
}

async fn create_notice(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Json(notice): Json<PaymentNotice>,
) -> Result<Json<i64>, ApiError> {
    require_write(&claims)?;
    let stored_file = notice
        .image_data
        .as_deref()
        .and_then(|raw| save_receipt_image(&state.config.media_storage_dir, raw).ok());
    let st = if notice.status.is_empty() { "InTransit" } else { &notice.status };

    let notice_id: i64 = sqlx::query_scalar(
        "INSERT INTO payment_notices (deal_id, amount, channel, payer_name, reference_note, notice_date, image_data, status, payment_id)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9) RETURNING id",
    )
    .bind(&notice.deal_id)
    .bind(notice.amount)
    .bind(&notice.channel)
    .bind(&notice.payer_name)
    .bind(&notice.reference_note)
    .bind(&notice.notice_date)
    .bind(stored_file)
    .bind(st)
    .bind(notice.payment_id)
    .fetch_one(&state.db)
    .await?;

    if !notice.deal_id.is_empty() && notice.deal_id != "UNASSIGNED" && notice.amount > 0.0 {
        let payer = notice.payer_name.clone().unwrap_or_else(|| "CLIENTE (Comprobante)".to_string());
        let ref_text = format!(
            "Comprobante WhatsApp #{} ({})",
            notice_id,
            notice.reference_note.as_deref().unwrap_or("Acreditación directa a 48h")
        );
        let p = Payment {
            id: None,
            deal_id: notice.deal_id,
            bank_transaction_id: None,
            payment_date: notice.notice_date,
            amount: notice.amount,
            payment_method: notice.channel,
            reference: ref_text,
            payer_name: payer,
            receipt_issued: true,
            created_at: None,
        };
        if let Ok(pid) = apply_payment_pg(&state.db, &p, Some(claims.sub)).await {
            let _ = sqlx::query("UPDATE payment_notices SET payment_id = $1 WHERE id = $2")
                .bind(pid)
                .bind(notice_id)
                .execute(&state.db)
                .await;
        }
    }

    Ok(Json(notice_id))
}

async fn dismiss_notice(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(notice_id): Path<i64>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_write(&claims)?;
    let pid: Option<Option<i64>> = sqlx::query_scalar("SELECT payment_id FROM payment_notices WHERE id = $1")
        .bind(notice_id)
        .fetch_optional(&state.db)
        .await?;
    if let Some(Some(payment_id)) = pid {
        let _ = revert_payment_by_id_pg(&state.db, payment_id, Some("Aviso de pago descartado"), Some(claims.sub)).await;
    }
    sqlx::query("UPDATE payment_notices SET status = 'Dismissed' WHERE id = $1")
        .bind(notice_id)
        .execute(&state.db)
        .await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/payments/manual", post(record_manual))
        .route("/payments/by-deal/{deal_id}", get(get_by_deal))
        .route("/payments/{id}/receipt", get(generate_receipt))
        .route("/payments/{id}/revert", post(revert_payment))
        .route("/payment-notices", get(list_notices).post(create_notice))
        .route("/payment-notices/{id}/dismiss", post(dismiss_notice))
}
