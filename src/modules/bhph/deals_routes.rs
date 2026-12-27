use axum::{
    extract::{Multipart, Path, State},
    routing::{get, post, put},
    Json, Router,
};
use serde::{Deserialize, Serialize};

use crate::{
    auth::{require_write, AuthUser},
    domain::{
        dealer_center_parser::{parse_dealer_center_pdf, parse_dealer_center_text},
        insurance_parser::{parse_insurance_excel, InsuranceImportResult},
        metrics_service::get_dashboard_metrics_from_enriched,
    },
    error::ApiError,
    models::{
        DashboardMetricsDto, Deal, DealDiscrepancy, DiscrepancyPaymentProof, EnrichedDealDto,
        MissingDealDiscrepancy, PaymentArrangement, PupContract, PupInstallment,
    },
    state::AppState,
};

use super::queries::{
    fetch_all_deals_raw, fetch_enriched_deals, map_pup_row, rematch_pending_transactions,
};

#[derive(Debug, Serialize, Deserialize)]
pub struct ImportDealsResultDto {
    pub total_processed: usize,
    pub new_inserted: usize,
    pub existing_preserved: usize,
    pub rematched_transactions: usize,
    pub discrepancies: Vec<DealDiscrepancy>,
    pub missing_deals: Vec<MissingDealDiscrepancy>,
}

#[derive(Deserialize)]
pub struct TextContentPayload {
    pub content: String,
}

#[derive(Deserialize)]
pub struct CadencePayload {
    pub payment_frequency: String,
}

#[derive(Deserialize)]
pub struct WhatsAppUrlPayload {
    pub whatsapp_group_url: Option<String>,
}

#[derive(Deserialize)]
pub struct InsurancePayload {
    pub insurance_company: Option<String>,
    pub insurance_policy_no: Option<String>,
    pub insurance_due_date: Option<String>,
    pub insurance_status: Option<String>,
}

#[derive(Deserialize)]
pub struct CalibratePayload {
    pub due_amount: f64,
    pub days_past_due: i32,
    pub next_due_date: String,
    pub note: String,
}

async fn get_metrics(
    State(state): State<AppState>,
    AuthUser(_claims): AuthUser,
) -> Result<Json<DashboardMetricsDto>, ApiError> {
    let enriched = fetch_enriched_deals(&state.db).await?;
    Ok(Json(get_dashboard_metrics_from_enriched(&enriched)))
}

async fn get_deals(
    State(state): State<AppState>,
    AuthUser(_claims): AuthUser,
) -> Result<Json<Vec<EnrichedDealDto>>, ApiError> {
    Ok(Json(fetch_enriched_deals(&state.db).await?))
}

async fn get_deal_by_id(
    State(state): State<AppState>,
    AuthUser(_claims): AuthUser,
    Path(deal_id): Path<String>,
) -> Result<Json<Option<Deal>>, ApiError> {
    let all = fetch_all_deals_raw(&state.db).await?;
    Ok(Json(all.into_iter().find(|d| d.deal_id == deal_id)))
}

async fn save_deal(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Json(deal): Json<Deal>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_write(&claims)?;
    sqlx::query(
        "INSERT INTO deals (
            deal_id, buyer_name, phone, email, vehicle_desc, stock_no, vin, deal_date,
            principal_balance, interest_balance, total_balance, contracted_payment, due_amount,
            next_due_date, days_past_due, remaining_payments, down_payment_balance, status,
            insurance_company, insurance_policy_no, insurance_due_date, insurance_status,
            payment_frequency, whatsapp_group_url, updated_at
        ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23,$24,NOW())
        ON CONFLICT (deal_id) DO UPDATE SET
            buyer_name=EXCLUDED.buyer_name, phone=EXCLUDED.phone, email=EXCLUDED.email,
            vehicle_desc=EXCLUDED.vehicle_desc, stock_no=EXCLUDED.stock_no, vin=EXCLUDED.vin,
            deal_date=EXCLUDED.deal_date, principal_balance=EXCLUDED.principal_balance,
            interest_balance=EXCLUDED.interest_balance, total_balance=EXCLUDED.total_balance,
            contracted_payment=EXCLUDED.contracted_payment, due_amount=EXCLUDED.due_amount,
            next_due_date=EXCLUDED.next_due_date, days_past_due=EXCLUDED.days_past_due,
            remaining_payments=EXCLUDED.remaining_payments, down_payment_balance=EXCLUDED.down_payment_balance,
            status=EXCLUDED.status, insurance_company=EXCLUDED.insurance_company,
            insurance_policy_no=EXCLUDED.insurance_policy_no, insurance_due_date=EXCLUDED.insurance_due_date,
            insurance_status=EXCLUDED.insurance_status, payment_frequency=EXCLUDED.payment_frequency,
            whatsapp_group_url=EXCLUDED.whatsapp_group_url, updated_at=NOW()",
    )
    .bind(&deal.deal_id).bind(&deal.buyer_name).bind(&deal.phone).bind(&deal.email)
    .bind(&deal.vehicle_desc).bind(&deal.stock_no).bind(&deal.vin).bind(&deal.deal_date)
    .bind(deal.principal_balance).bind(deal.interest_balance).bind(deal.total_balance)
    .bind(deal.contracted_payment).bind(deal.due_amount).bind(&deal.next_due_date)
    .bind(deal.days_past_due).bind(deal.remaining_payments).bind(deal.down_payment_balance)
    .bind(format!("{:?}", deal.status).to_uppercase())
    .bind(&deal.insurance_company).bind(&deal.insurance_policy_no)
    .bind(&deal.insurance_due_date).bind(&deal.insurance_status)
    .bind(deal.payment_frequency.as_deref().unwrap_or("BIWEEKLY"))
    .bind(&deal.whatsapp_group_url)
    .execute(&state.db)
    .await?;

    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn update_cadence(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(deal_id): Path<String>,
    Json(payload): Json<CadencePayload>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_write(&claims)?;
    let norm = match payload.payment_frequency.to_uppercase().as_str() {
        "WEEKLY" => "WEEKLY",
        "MONTHLY" => "MONTHLY",
        _ => "BIWEEKLY",
    };
    sqlx::query("UPDATE deals SET payment_frequency = $1, updated_at = NOW() WHERE deal_id = $2")
        .bind(norm)
        .bind(&deal_id)
        .execute(&state.db)
        .await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn update_whatsapp_url(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(deal_id): Path<String>,
    Json(payload): Json<WhatsAppUrlPayload>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_write(&claims)?;
    let clean = payload.whatsapp_group_url.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if let Some(u) = clean {
        if !u.starts_with("https://") && !u.starts_with("http://") && !u.starts_with("whatsapp://") {
            return Err(ApiError::BadRequest("El enlace debe comenzar con https:// o whatsapp://".to_string()));
        }
    }
    sqlx::query("UPDATE deals SET whatsapp_group_url = $1, updated_at = NOW() WHERE deal_id = $2")
        .bind(clean)
        .bind(&deal_id)
        .execute(&state.db)
        .await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn update_insurance(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(deal_id): Path<String>,
    Json(p): Json<InsurancePayload>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_write(&claims)?;
    sqlx::query(
        "UPDATE deals SET insurance_company = $1, insurance_policy_no = $2, insurance_due_date = $3,
                insurance_status = COALESCE($4, insurance_status, 'Active'), updated_at = NOW()
         WHERE deal_id = $5",
    )
    .bind(p.insurance_company)
    .bind(p.insurance_policy_no)
    .bind(p.insurance_due_date)
    .bind(p.insurance_status)
    .bind(&deal_id)
    .execute(&state.db)
    .await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn import_insurance_xlsx(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    mut multipart: Multipart,
) -> Result<Json<InsuranceImportResult>, ApiError> {
    require_write(&claims)?;
    let bytes = read_first_file(&mut multipart).await?;
    let records = parse_insurance_excel(&bytes).map_err(ApiError::BadRequest)?;

    let mut tx = state.db.begin().await?;
    let mut updated_deals = 0;
    let mut vins_updated = 0;
    let mut not_found_deals = Vec::new();

    for rec in &records {
        let mut matched: Option<(String, Option<String>)> = sqlx::query_as(
            "SELECT deal_id, vin FROM deals WHERE deal_id = $1",
        )
        .bind(&rec.deal_id)
        .fetch_optional(&mut *tx)
        .await?;

        if matched.is_none() {
            matched = sqlx::query_as(
                "SELECT deal_id, vin FROM deals WHERE LOWER(TRIM(buyer_name)) = LOWER(TRIM($1))",
            )
            .bind(&rec.client_name)
            .fetch_optional(&mut *tx)
            .await?;
        }

        if let Some((did, curr_vin)) = matched {
            if !rec.vin.is_empty() && curr_vin.as_deref() != Some(rec.vin.as_str()) {
                vins_updated += 1;
            }
            sqlx::query(
                "UPDATE deals SET
                    vin = CASE WHEN $1 != '' THEN $1 ELSE vin END,
                    insurance_company = CASE WHEN $2 != '' THEN $2 ELSE insurance_company END,
                    insurance_policy_no = CASE WHEN $3 != '' THEN $3 ELSE insurance_policy_no END,
                    insurance_status = 'Active', updated_at = NOW()
                 WHERE deal_id = $4",
            )
            .bind(&rec.vin)
            .bind(&rec.insurance_company)
            .bind(&rec.policy_no)
            .bind(&did)
            .execute(&mut *tx)
            .await?;
            updated_deals += 1;
        } else {
            not_found_deals.push(format!("Deal #{} ({})", rec.deal_id, rec.client_name));
        }
    }
    tx.commit().await?;

    Ok(Json(InsuranceImportResult {
        total_rows: records.len(),
        updated_deals,
        vins_updated,
        not_found_deals,
    }))
}

async fn calibrate_deal(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(deal_id): Path<String>,
    Json(p): Json<CalibratePayload>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_write(&claims)?;
    let status = if p.due_amount > 0.001 { "DELINQUENT" } else { "ACTIVE" };
    sqlx::query("UPDATE deals SET due_amount = $1, days_past_due = $2, next_due_date = $3, status = $4, updated_at = NOW() WHERE deal_id = $5")
        .bind(p.due_amount)
        .bind(p.days_past_due)
        .bind(&p.next_due_date)
        .bind(status)
        .bind(&deal_id)
        .execute(&state.db)
        .await?;
    sqlx::query("INSERT INTO arrangements (deal_id, status, note, created_by) VALUES ($1, 'HISTORICAL_CALIBRATION', $2, $3)")
        .bind(&deal_id)
        .bind(&p.note)
        .bind(claims.sub)
        .execute(&state.db)
        .await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn get_pup(
    State(state): State<AppState>,
    AuthUser(_claims): AuthUser,
    Path(deal_id): Path<String>,
) -> Result<Json<Vec<PupInstallment>>, ApiError> {
    let rows: Vec<(i64, String, i32, String, f64, f64, String, String, bool, Option<String>)> = sqlx::query_as(
        "SELECT id, deal_id, sequence_num, due_date, amount, tag_amount, description, installment_type, is_paid, paid_date
         FROM pup_installments WHERE deal_id = $1 ORDER BY sequence_num ASC",
    )
    .bind(&deal_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows.into_iter().map(map_pup_row).collect()))
}

async fn save_pup(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Json(contract): Json<PupContract>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_write(&claims)?;
    let mut tx = state.db.begin().await?;
    sqlx::query("DELETE FROM pup_installments WHERE deal_id = $1")
        .bind(&contract.deal_id)
        .execute(&mut *tx)
        .await?;
    for inst in &contract.installments {
        sqlx::query(
            "INSERT INTO pup_installments (deal_id, sequence_num, due_date, amount, tag_amount, description, installment_type, is_paid, paid_date)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)",
        )
        .bind(&contract.deal_id)
        .bind(inst.sequence_num)
        .bind(&inst.due_date)
        .bind(inst.amount)
        .bind(inst.tag_amount)
        .bind(&inst.description)
        .bind(format!("{:?}", inst.installment_type))
        .bind(inst.is_paid)
        .bind(&inst.paid_date)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn save_arrangement(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Json(arr): Json<PaymentArrangement>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_write(&claims)?;
    sqlx::query("INSERT INTO arrangements (deal_id, status, note, promise_date, created_by) VALUES ($1,$2,$3,$4,$5)")
        .bind(&arr.deal_id)
        .bind(format!("{:?}", arr.status))
        .bind(&arr.note)
        .bind(&arr.promise_date)
        .bind(claims.sub)
        .execute(&state.db)
        .await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn read_first_file(multipart: &mut Multipart) -> Result<Vec<u8>, ApiError> {
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|_| ApiError::BadRequest("Carga multipart inválida.".to_string()))?
    {
        let data = field
            .bytes()
            .await
            .map_err(|_| ApiError::BadRequest("No se pudo leer el archivo enviado.".to_string()))?;
        if !data.is_empty() {
            return Ok(data.to_vec());
        }
    }
    Err(ApiError::BadRequest("No se recibió ningún archivo.".to_string()))
}

async fn import_dc_pdf(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    mut multipart: Multipart,
) -> Result<Json<ImportDealsResultDto>, ApiError> {
    require_write(&claims)?;
    let bytes = read_first_file(&mut multipart).await?;
    let deals = parse_dealer_center_pdf(&bytes).map_err(ApiError::BadRequest)?;
    save_deals_batch_pg(&state, &deals).await.map(Json)
}

async fn import_dc_text(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Json(payload): Json<TextContentPayload>,
) -> Result<Json<ImportDealsResultDto>, ApiError> {
    require_write(&claims)?;
    let deals = parse_dealer_center_text(&payload.content);
    if deals.is_empty() {
        return Err(ApiError::BadRequest("No se encontraron cuentas válidas en el texto.".to_string()));
    }
    save_deals_batch_pg(&state, &deals).await.map(Json)
}

async fn import_dc_batch(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Json(deals): Json<Vec<Deal>>,
) -> Result<Json<ImportDealsResultDto>, ApiError> {
    require_write(&claims)?;
    save_deals_batch_pg(&state, &deals).await.map(Json)
}

async fn audit_discrepancies_handler(
    State(state): State<AppState>,
    AuthUser(_claims): AuthUser,
    Json(list): Json<Vec<DealDiscrepancy>>,
) -> Result<Json<Vec<DealDiscrepancy>>, ApiError> {
    let mut out = Vec::with_capacity(list.len());
    for mut disc in list {
        enrich_discrepancy(&state.db, &mut disc).await?;
        out.push(disc);
    }
    Ok(Json(out))
}

async fn enrich_discrepancy(db: &sqlx::PgPool, disc: &mut DealDiscrepancy) -> Result<(), ApiError> {
    let diff_signed = disc.imported_due_amount - disc.current_due_amount;
    let p_rows: Vec<(i64, f64, String, String, String)> = sqlx::query_as(
        "SELECT id, amount, payment_date, payment_method, reference FROM payments
         WHERE deal_id = $1 ORDER BY payment_date DESC, id DESC LIMIT 5",
    )
    .bind(&disc.deal_id)
    .fetch_all(db)
    .await?;

    let recent_payments: Vec<DiscrepancyPaymentProof> = p_rows
        .into_iter()
        .map(|r| DiscrepancyPaymentProof {
            payment_id: r.0,
            amount: r.1,
            payment_date: r.2,
            payment_method: r.3,
            reference: r.4,
        })
        .collect();

    let (just, direct, note) = if diff_signed > 0.0 {
        if let Some(mp) = recent_payments.iter().find(|p| (p.amount - diff_signed).abs() <= 2.0) {
            (true, false, format!("💡 Pago justificado: recibo registrado por ${:.2} ({}) del {}.", mp.amount, mp.payment_method, mp.payment_date))
        } else {
            let sum: f64 = recent_payments.iter().map(|p| p.amount).sum();
            if (sum - diff_signed).abs() <= 2.0 && sum > 0.0 {
                (true, false, format!("💡 Pagos justificados: {} recibos suman ${:.2}.", recent_payments.len(), sum))
            } else {
                (false, false, "⚠️ DealerCenter registra mayor deuda sin recibos recientes que cubran la diferencia.".to_string())
            }
        }
    } else {
        (false, true, format!("ℹ️ Posible cobro directo en concesionaria (${:.2} menos en DealerCenter).", -diff_signed))
    };

    disc.recent_payments = recent_payments;
    disc.is_justified_by_local_payment = just;
    disc.possible_direct_dealer_payment = direct;
    disc.audit_note = note;
    Ok(())
}

async fn save_deals_batch_pg(state: &AppState, deals: &[Deal]) -> Result<ImportDealsResultDto, ApiError> {
    let mut tx = state.db.begin().await?;
    let mut new_inserted = 0usize;
    let mut existing_preserved = 0usize;
    let mut discrepancies = Vec::new();

    for deal in deals {
        let existing: Option<(String, f64, i32, String)> = sqlx::query_as(
            "SELECT buyer_name, due_amount, days_past_due, next_due_date FROM deals WHERE deal_id = $1",
        )
        .bind(&deal.deal_id)
        .fetch_optional(&mut *tx)
        .await?;

        if let Some((buyer_name, curr_due, curr_dpd, curr_due_date)) = existing {
            existing_preserved += 1;
            if (deal.due_amount - curr_due).abs() > 5.0 {
                discrepancies.push(DealDiscrepancy {
                    deal_id: deal.deal_id.clone(),
                    buyer_name: if !buyer_name.is_empty() { buyer_name } else { deal.buyer_name.clone() },
                    current_due_amount: curr_due,
                    imported_due_amount: deal.due_amount,
                    current_days_past_due: curr_dpd,
                    imported_days_past_due: deal.days_past_due,
                    current_next_due_date: curr_due_date,
                    imported_next_due_date: deal.next_due_date.clone(),
                    recent_payments: Vec::new(),
                    is_justified_by_local_payment: false,
                    possible_direct_dealer_payment: false,
                    audit_note: String::new(),
                    payment_frequency: deal.payment_frequency.clone(),
                    contracted_payment: deal.contracted_payment,
                });
            }
            sqlx::query(
                "UPDATE deals SET
                    phone = CASE WHEN $2 IS NOT NULL AND $2 != '' THEN $2 ELSE phone END,
                    email = CASE WHEN $3 IS NOT NULL AND $3 != '' THEN $3 ELSE email END,
                    vehicle_desc = $4, stock_no = $5, vin = $6,
                    principal_balance = $7, interest_balance = $8, total_balance = $9, contracted_payment = $10,
                    due_amount = CASE WHEN $11 = 0.0 AND due_amount > 0.0 THEN due_amount ELSE $11 END,
                    next_due_date = CASE WHEN $11 = 0.0 AND due_amount > 0.0 THEN next_due_date ELSE $12 END,
                    days_past_due = CASE WHEN $11 = 0.0 AND due_amount > 0.0 THEN days_past_due ELSE $13 END,
                    remaining_payments = $14, down_payment_balance = $15,
                    status = CASE
                        WHEN UPPER(status) IN ('IN_REPO','INREPO','REPOSSESSED','BULK') THEN status
                        WHEN $11 = 0.0 AND due_amount > 0.0 THEN status
                        ELSE $16
                    END,
                    payment_frequency = CASE WHEN $17 != '' THEN $17 ELSE payment_frequency END,
                    buyer_name = CASE WHEN $18 != '' AND (buyer_name LIKE 'CLIENTE #%' OR buyer_name = '') THEN $18 ELSE buyer_name END,
                    updated_at = NOW()
                 WHERE deal_id = $1",
            )
            .bind(&deal.deal_id).bind(&deal.phone).bind(&deal.email)
            .bind(&deal.vehicle_desc).bind(&deal.stock_no).bind(&deal.vin)
            .bind(deal.principal_balance).bind(deal.interest_balance).bind(deal.total_balance)
            .bind(deal.contracted_payment).bind(deal.due_amount).bind(&deal.next_due_date)
            .bind(deal.days_past_due).bind(deal.remaining_payments).bind(deal.down_payment_balance)
            .bind(format!("{:?}", deal.status).to_uppercase())
            .bind(deal.payment_frequency.as_deref().unwrap_or(""))
            .bind(&deal.buyer_name)
            .execute(&mut *tx)
            .await?;
        } else {
            new_inserted += 1;
            sqlx::query(
                "INSERT INTO deals (
                    deal_id, buyer_name, phone, email, vehicle_desc, stock_no, vin, deal_date,
                    principal_balance, interest_balance, total_balance, contracted_payment, due_amount,
                    next_due_date, days_past_due, remaining_payments, down_payment_balance, status,
                    insurance_company, insurance_policy_no, insurance_due_date, insurance_status,
                    payment_frequency, whatsapp_group_url, updated_at
                ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23,$24,NOW())",
            )
            .bind(&deal.deal_id).bind(&deal.buyer_name).bind(&deal.phone).bind(&deal.email)
            .bind(&deal.vehicle_desc).bind(&deal.stock_no).bind(&deal.vin).bind(&deal.deal_date)
            .bind(deal.principal_balance).bind(deal.interest_balance).bind(deal.total_balance)
            .bind(deal.contracted_payment).bind(deal.due_amount).bind(&deal.next_due_date)
            .bind(deal.days_past_due).bind(deal.remaining_payments).bind(deal.down_payment_balance)
            .bind(format!("{:?}", deal.status).to_uppercase())
            .bind(&deal.insurance_company).bind(&deal.insurance_policy_no)
            .bind(&deal.insurance_due_date).bind(&deal.insurance_status)
            .bind(deal.payment_frequency.as_deref().unwrap_or("BIWEEKLY"))
            .bind(&deal.whatsapp_group_url)
            .execute(&mut *tx)
            .await?;
        }
    }

    let imported_ids: std::collections::HashSet<&str> = deals.iter().map(|d| d.deal_id.as_str()).collect();
    let active_rows: Vec<(String, String, String, f64, f64, i32, String)> = sqlx::query_as(
        "SELECT deal_id, buyer_name, vehicle_desc, total_balance, due_amount, days_past_due, status
         FROM deals WHERE deal_id != 'SALES' AND UPPER(status) IN ('ACTIVE','DELINQUENT','IN_REPO','INREPO')",
    )
    .fetch_all(&mut *tx)
    .await?;

    let missing_deals: Vec<MissingDealDiscrepancy> = active_rows
        .into_iter()
        .filter(|r| !imported_ids.contains(r.0.as_str()))
        .map(|r| MissingDealDiscrepancy {
            deal_id: r.0,
            buyer_name: r.1,
            vehicle_desc: r.2,
            total_balance: r.3,
            due_amount: r.4,
            days_past_due: r.5,
            current_status: r.6,
        })
        .collect();

    tx.commit().await?;

    for d in &mut discrepancies {
        enrich_discrepancy(&state.db, d).await?;
    }
    let rematched_transactions = rematch_pending_transactions(&state.db).await?;

    Ok(ImportDealsResultDto {
        total_processed: new_inserted + existing_preserved,
        new_inserted,
        existing_preserved,
        rematched_transactions,
        discrepancies,
        missing_deals,
    })
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/metrics", get(get_metrics))
        .route("/deals", get(get_deals).post(save_deal))
        .route("/deals/import-batch", post(import_dc_batch))
        .route("/deals/import-dealer-center-pdf", post(import_dc_pdf))
        .route("/deals/import-dealer-center-text", post(import_dc_text))
        .route("/deals/import-insurance-excel", post(import_insurance_xlsx))
        .route("/deals/audit-discrepancies", post(audit_discrepancies_handler))
        .route("/deals/{id}", get(get_deal_by_id))
        .route("/deals/{id}/cadence", put(update_cadence))
        .route("/deals/{id}/whatsapp-group", put(update_whatsapp_url))
        .route("/deals/{id}/insurance", put(update_insurance))
        .route("/deals/{id}/calibrate", post(calibrate_deal))
        .route("/deals/{id}/pup", get(get_pup))
        .route("/pup-contracts", post(save_pup))
        .route("/arrangements", post(save_arrangement))
}
