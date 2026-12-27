use axum::{
    extract::{Multipart, Path, State},
    routing::{delete, get, post},
    Json, Router,
};
use serde::Deserialize;

use crate::{
    auth::{require_write, AuthUser},
    domain::{
        chase_parser::{parse_chase_csv_content, parse_chase_pdf},
        match_engine::reconcile_batch_with_notices,
    },
    error::ApiError,
    models::{
        ApplySplitPayload, BankTransaction, ConfirmReconciliationPayload, PayerAlias, Payment,
    },
    state::AppState,
};

use super::{
    deals_routes::read_first_file,
    payments_routes::{apply_payment_pg, fetch_notices_pg},
    queries::{fetch_all_aliases, fetch_all_deals_raw, parse_bank_channel, parse_recon_status},
};

#[derive(Deserialize)]
pub struct ChaseCsvPayload {
    pub csv_content: String,
}

async fn fetch_bank_txs_raw(db: &sqlx::PgPool) -> Result<Vec<BankTransaction>, ApiError> {
    let rows: Vec<(
        i64, String, String, f64, String, Option<String>, Option<String>,
        Option<String>, i32, String, Option<String>,
    )> = sqlx::query_as(
        "SELECT bt.id, bt.posting_date, bt.raw_description, bt.amount, bt.channel,
                bt.extracted_payer_name, bt.reference_code, bt.matched_deal_id, bt.match_score,
                bt.status, d.buyer_name
         FROM bank_transactions bt LEFT JOIN deals d ON bt.matched_deal_id = d.deal_id
         ORDER BY bt.id DESC",
    )
    .fetch_all(db)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| BankTransaction {
            id: Some(r.0),
            posting_date: r.1,
            raw_description: r.2,
            amount: r.3,
            channel: parse_bank_channel(&r.4),
            extracted_payer_name: r.5,
            reference_code: r.6,
            matched_deal_id: r.7,
            matched_buyer_name: r.10,
            match_score: r.8,
            status: parse_recon_status(&r.9),
            suggested_split: None,
            matched_notice_id: None,
            notice_note: None,
        })
        .collect())
}

async fn clean_and_process_ach(state: &AppState) -> Result<(), ApiError> {
    let _ = sqlx::query(
        "DELETE FROM bank_transactions WHERE posting_date LIKE '%/2051%' OR posting_date LIKE '%/2050%' OR amount >= 100000.0",
    )
    .execute(&state.db)
    .await;

    let returns: Vec<(i64, String, String, f64, Option<String>, Option<String>, Option<String>)> =
        sqlx::query_as(
            "SELECT id, posting_date, raw_description, amount, reference_code, extracted_payer_name, matched_deal_id
             FROM bank_transactions
             WHERE raw_description LIKE '%Debit Return%' AND status NOT IN ('Applied', 'Ignored')",
        )
        .fetch_all(&state.db)
        .await?;

    for (dr_id, posting_date, raw_desc, amount, ref_code, payer, matched_deal) in returns {
        let abs_amt = amount.abs();
        let mut orig: Option<(i64, Option<String>, String)> = None;

        if let Some(ref rc) = ref_code {
            if !rc.is_empty() {
                orig = sqlx::query_as(
                    "SELECT id, matched_deal_id, status FROM bank_transactions
                     WHERE reference_code = $1 AND id != $2 AND raw_description NOT LIKE '%Debit Return%'
                     ORDER BY id DESC LIMIT 1",
                )
                .bind(rc)
                .bind(dr_id)
                .fetch_optional(&state.db)
                .await?;
            }
        }
        if orig.is_none() {
            if let Some(ref py) = payer {
                if !py.is_empty() {
                    orig = sqlx::query_as(
                        "SELECT id, matched_deal_id, status FROM bank_transactions
                         WHERE extracted_payer_name = $1 AND ABS(amount - $2) < 0.01 AND id != $3
                           AND raw_description NOT LIKE '%Debit Return%'
                         ORDER BY id DESC LIMIT 1",
                    )
                    .bind(py)
                    .bind(abs_amt)
                    .bind(dr_id)
                    .fetch_optional(&state.db)
                    .await?;
                }
            }
        }

        let deal_to_link = orig
            .as_ref()
            .and_then(|(_, d, _)| d.clone())
            .or(matched_deal);

        if let Some((_, _, orig_status)) = orig {
            if orig_status == "Applied" {
                if let Some(ref d_id) = deal_to_link {
                    let exists: Option<i32> = sqlx::query_scalar(
                        "SELECT 1 FROM payments WHERE bank_transaction_id = $1 LIMIT 1",
                    )
                    .bind(dr_id)
                    .fetch_optional(&state.db)
                    .await?;
                    if exists.is_none() {
                        let p = Payment {
                            id: None,
                            deal_id: d_id.clone(),
                            bank_transaction_id: Some(dr_id),
                            payment_date: posting_date,
                            amount: -abs_amt,
                            payment_method: "ACHCOLLECTION".to_string(),
                            reference: raw_desc,
                            payer_name: payer.unwrap_or_else(|| "BANCARIO ACH".to_string()),
                            receipt_issued: false,
                            created_at: None,
                        };
                        let _ = apply_payment_pg(&state.db, &p, None).await;
                    }
                }
            }
        }
        if let Some(d_id) = deal_to_link {
            let _ = sqlx::query(
                "UPDATE bank_transactions SET matched_deal_id = $1 WHERE id = $2 AND matched_deal_id IS NULL",
            )
            .bind(d_id)
            .bind(dr_id)
            .execute(&state.db)
            .await;
        }
    }
    Ok(())
}

async fn persist_and_list_chase(
    state: &AppState,
    mut incoming: Vec<BankTransaction>,
) -> Result<Vec<BankTransaction>, ApiError> {
    let deals = fetch_all_deals_raw(&state.db).await?;
    let aliases = fetch_all_aliases(&state.db).await?;
    let notices = fetch_notices_pg(state, true).await?;
    reconcile_batch_with_notices(&mut incoming, &deals, &aliases, &notices);

    for t in &incoming {
        sqlx::query(
            "INSERT INTO bank_transactions (posting_date, raw_description, amount, channel, extracted_payer_name, reference_code, matched_deal_id, match_score, status)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)
             ON CONFLICT (posting_date, raw_description, amount) DO NOTHING",
        )
        .bind(&t.posting_date)
        .bind(&t.raw_description)
        .bind(t.amount)
        .bind(format!("{:?}", t.channel))
        .bind(&t.extracted_payer_name)
        .bind(&t.reference_code)
        .bind(&t.matched_deal_id)
        .bind(t.match_score)
        .bind(format!("{:?}", t.status))
        .execute(&state.db)
        .await?;
    }

    clean_and_process_ach(state).await?;
    let mut txs = fetch_bank_txs_raw(&state.db).await?;
    reconcile_batch_with_notices(&mut txs, &deals, &aliases, &notices);
    Ok(txs)
}

async fn list_transactions(
    State(state): State<AppState>,
    AuthUser(_claims): AuthUser,
) -> Result<Json<Vec<BankTransaction>>, ApiError> {
    clean_and_process_ach(&state).await?;
    let mut txs = fetch_bank_txs_raw(&state.db).await?;
    let deals = fetch_all_deals_raw(&state.db).await?;
    let aliases = fetch_all_aliases(&state.db).await?;
    let notices = fetch_notices_pg(&state, true).await?;
    reconcile_batch_with_notices(&mut txs, &deals, &aliases, &notices);
    Ok(Json(txs))
}

async fn import_csv(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Json(p): Json<ChaseCsvPayload>,
) -> Result<Json<Vec<BankTransaction>>, ApiError> {
    require_write(&claims)?;
    let txs = parse_chase_csv_content(&p.csv_content).map_err(ApiError::BadRequest)?;
    Ok(Json(persist_and_list_chase(&state, txs).await?))
}

async fn import_pdf(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    mut multipart: Multipart,
) -> Result<Json<Vec<BankTransaction>>, ApiError> {
    require_write(&claims)?;
    let bytes = read_first_file(&mut multipart).await?;
    let txs = parse_chase_pdf(&bytes).map_err(ApiError::BadRequest)?;
    Ok(Json(persist_and_list_chase(&state, txs).await?))
}

async fn confirm_recon(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Json(payload): Json<ConfirmReconciliationPayload>,
) -> Result<Json<i64>, ApiError> {
    require_write(&claims)?;
    let all = fetch_bank_txs_raw(&state.db).await?;
    let tx = all
        .into_iter()
        .find(|t| t.id == Some(payload.transaction_id))
        .ok_or_else(|| ApiError::NotFound("Transacción bancaria no encontrada.".to_string()))?;

    let amount_to_apply = payload.custom_amount.unwrap_or(tx.amount);
    let payer_name = tx.extracted_payer_name.clone().unwrap_or_else(|| "BANCARIO / ZELLE".to_string());

    if payload.save_as_alias {
        let alias_str = payload.alias_name.or_else(|| tx.extracted_payer_name.clone()).unwrap_or_default();
        if !alias_str.trim().is_empty() {
            let _ = sqlx::query(
                "INSERT INTO payer_aliases (deal_id, alias_name, notes) VALUES ($1, $2, 'Alias desde conciliación Chase')
                 ON CONFLICT (deal_id, alias_name) DO NOTHING",
            )
            .bind(&payload.deal_id)
            .bind(alias_str.trim().to_uppercase())
            .execute(&state.db)
            .await;
        }
    }

    let pending = fetch_notices_pg(&state, true).await?;
    if let Some(notice) = pending
        .into_iter()
        .find(|n| n.deal_id == payload.deal_id && (n.amount - amount_to_apply).abs() < 0.01)
    {
        if let Some(nid) = notice.id {
            sqlx::query("UPDATE payment_notices SET status = 'Reconciled', matched_bank_tx_id = $1 WHERE id = $2")
                .bind(payload.transaction_id)
                .bind(nid)
                .execute(&state.db)
                .await?;
        }
        if let Some(existing_pid) = notice.payment_id {
            sqlx::query("UPDATE payments SET bank_transaction_id = $1 WHERE id = $2")
                .bind(payload.transaction_id)
                .bind(existing_pid)
                .execute(&state.db)
                .await?;
            sqlx::query("UPDATE bank_transactions SET status = 'Applied', matched_deal_id = $1 WHERE id = $2")
                .bind(&payload.deal_id)
                .bind(payload.transaction_id)
                .execute(&state.db)
                .await?;
            return Ok(Json(existing_pid));
        }
    }

    let payment = Payment {
        id: None,
        deal_id: payload.deal_id,
        bank_transaction_id: Some(payload.transaction_id),
        payment_date: tx.posting_date,
        amount: amount_to_apply,
        payment_method: format!("{:?}", tx.channel),
        reference: tx.raw_description,
        payer_name,
        receipt_issued: false,
        created_at: None,
    };
    Ok(Json(apply_payment_pg(&state.db, &payment, Some(claims.sub)).await?))
}

async fn apply_split(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Json(payload): Json<ApplySplitPayload>,
) -> Result<Json<Vec<i64>>, ApiError> {
    require_write(&claims)?;
    let all = fetch_bank_txs_raw(&state.db).await?;
    let tx = all
        .into_iter()
        .find(|t| t.id == Some(payload.transaction_id))
        .ok_or_else(|| ApiError::NotFound("Transacción bancaria no encontrada.".to_string()))?;

    let mut ids = Vec::new();
    for item in &payload.items {
        if item.amount.abs() < 0.001 {
            continue;
        }
        let payer_name = item
            .payer_name
            .clone()
            .or_else(|| tx.extracted_payer_name.clone())
            .unwrap_or_else(|| "DEPÓSITO DIVIDIDO".to_string());
        let p = Payment {
            id: None,
            deal_id: item.deal_id.clone(),
            bank_transaction_id: Some(payload.transaction_id),
            payment_date: tx.posting_date.clone(),
            amount: item.amount,
            payment_method: format!("{:?}", tx.channel),
            reference: format!("{} [SPLIT: {}]", tx.raw_description, item.note.as_deref().unwrap_or_default()),
            payer_name,
            receipt_issued: false,
            created_at: None,
        };
        ids.push(apply_payment_pg(&state.db, &p, Some(claims.sub)).await?);
    }

    let summary = payload.items.iter().map(|i| i.deal_id.as_str()).collect::<Vec<_>>().join("+");
    sqlx::query("UPDATE bank_transactions SET matched_deal_id = $1, status = 'Applied' WHERE id = $2")
        .bind(format!("SPLIT: {}", summary))
        .bind(payload.transaction_id)
        .execute(&state.db)
        .await?;

    Ok(Json(ids))
}

async fn revert_recon(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(tx_id): Path<i64>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_write(&claims)?;
    let mut tx = state.db.begin().await?;
    let pmts: Vec<(String, f64)> = sqlx::query_as("SELECT deal_id, amount FROM payments WHERE bank_transaction_id = $1")
        .bind(tx_id)
        .fetch_all(&mut *tx)
        .await?;

    for (deal_id, amount) in &pmts {
        if deal_id == "SALES" {
            continue;
        }
        sqlx::query(
            "UPDATE deals SET total_balance = total_balance + $1, principal_balance = principal_balance + $1,
                    due_amount = due_amount + $1,
                    status = CASE WHEN UPPER(status) IN ('PAID_OFF','PAIDOFF') THEN 'ACTIVE' ELSE status END,
                    updated_at = NOW()
             WHERE deal_id = $2",
        )
        .bind(amount)
        .bind(deal_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query("INSERT INTO arrangements (deal_id, status, note, created_by) VALUES ($1, 'PAYMENT_REVERTED', $2, $3)")
            .bind(deal_id)
            .bind(format!("Reversión contable de pago de ${:.2} por deshacer conciliación", amount))
            .bind(claims.sub)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("DELETE FROM payments WHERE bank_transaction_id = $1").bind(tx_id).execute(&mut *tx).await?;
    sqlx::query("UPDATE bank_transactions SET status = 'Unmatched', matched_deal_id = NULL WHERE id = $1").bind(tx_id).execute(&mut *tx).await?;
    sqlx::query("UPDATE payment_notices SET status = 'Pending', matched_bank_tx_id = NULL WHERE matched_bank_tx_id = $1").bind(tx_id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn ignore_tx(State(s): State<AppState>, AuthUser(c): AuthUser, Path(id): Path<i64>) -> Result<Json<serde_json::Value>, ApiError> {
    require_write(&c)?;
    sqlx::query("UPDATE bank_transactions SET status = 'Ignored' WHERE id = $1").bind(id).execute(&s.db).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn unignore_tx(State(s): State<AppState>, AuthUser(c): AuthUser, Path(id): Path<i64>) -> Result<Json<serde_json::Value>, ApiError> {
    require_write(&c)?;
    sqlx::query("UPDATE bank_transactions SET status = 'Unmatched' WHERE id = $1").bind(id).execute(&s.db).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn delete_tx(State(s): State<AppState>, AuthUser(c): AuthUser, Path(id): Path<i64>) -> Result<Json<serde_json::Value>, ApiError> {
    require_write(&c)?;
    sqlx::query("DELETE FROM bank_transactions WHERE id = $1").bind(id).execute(&s.db).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn get_aliases(State(s): State<AppState>, AuthUser(_): AuthUser) -> Result<Json<Vec<PayerAlias>>, ApiError> {
    Ok(Json(fetch_all_aliases(&s.db).await?))
}

async fn add_alias(State(s): State<AppState>, AuthUser(c): AuthUser, Json(a): Json<PayerAlias>) -> Result<Json<serde_json::Value>, ApiError> {
    require_write(&c)?;
    sqlx::query(
        "INSERT INTO payer_aliases (deal_id, alias_name, notes) VALUES ($1, $2, $3)
         ON CONFLICT (deal_id, alias_name) DO UPDATE SET notes = EXCLUDED.notes",
    )
    .bind(&a.deal_id)
    .bind(a.alias_name.trim().to_uppercase())
    .bind(&a.notes)
    .execute(&s.db)
    .await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/reconciliation/transactions", get(list_transactions))
        .route("/reconciliation/import-csv", post(import_csv))
        .route("/reconciliation/import-pdf", post(import_pdf))
        .route("/reconciliation/confirm", post(confirm_recon))
        .route("/reconciliation/split", post(apply_split))
        .route("/reconciliation/transactions/{id}/revert", post(revert_recon))
        .route("/reconciliation/transactions/{id}/ignore", post(ignore_tx))
        .route("/reconciliation/transactions/{id}/unignore", post(unignore_tx))
        .route("/reconciliation/transactions/{id}", delete(delete_tx))
        .route("/aliases", get(get_aliases).post(add_alias))
}
