use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;

use crate::{
    auth::{require_write, AuthUser},
    domain::deal_service::extract_year_month,
    error::ApiError,
    models::{
        AssignDealToBulkPayload, BulkDealAssignment, BulkPackage, BulkPackageSummaryDto,
        CreateBulkPackagePayload, MonthlyFinancialReportDto, MonthlyRevenueDto,
        PaymentReportItemDto, RevertBulkDealResultDto,
    },
    state::AppState,
};

use super::payments_routes::{DEALERSHIP_ADDRESS, DEALERSHIP_NAME, DEALERSHIP_PHONE};

#[derive(Deserialize, Default)]
pub struct RevertBulkPayload {
    pub notes: Option<String>,
}

async fn expected_revenue_pg(db: &sqlx::PgPool, target_month: &str) -> Result<f64, ApiError> {
    let mut total = 0.0;
    let deals: Vec<(String, f64, String)> = sqlx::query_as(
        "SELECT deal_date, contracted_payment, status FROM deals WHERE contracted_payment > 0",
    )
    .fetch_all(db)
    .await?;

    for (deal_date, payment, status) in deals {
        if let Some(start_ym) = extract_year_month(&deal_date) {
            if target_month > start_ym.as_str() {
                let st = status.to_uppercase();
                if !matches!(st.as_str(), "PAID_OFF" | "PAIDOFF" | "REPOSSESSED" | "CANCELLED" | "BULK") {
                    total += payment;
                }
            }
        }
    }

    let pups: Vec<(String, f64, f64)> =
        sqlx::query_as("SELECT due_date, amount, tag_amount FROM pup_installments")
            .fetch_all(db)
            .await?;
    for (due_date, amt, tag) in pups {
        if extract_year_month(&due_date).as_deref() == Some(target_month) {
            total += amt + tag;
        }
    }
    Ok(total)
}

async fn revenue_history(
    State(state): State<AppState>,
    AuthUser(_claims): AuthUser,
) -> Result<Json<Vec<MonthlyRevenueDto>>, ApiError> {
    let rows: Vec<(String, f64, String)> =
        sqlx::query_as("SELECT payment_date, amount, payment_method FROM payments")
            .fetch_all(&state.db)
            .await?;

    let mut map: std::collections::BTreeMap<String, (f64, usize, f64, f64, f64, f64)> =
        std::collections::BTreeMap::new();
    for (date_str, amount, method) in rows {
        if let Some(m) = extract_year_month(&date_str) {
            let e = map.entry(m).or_insert((0.0, 0, 0.0, 0.0, 0.0, 0.0));
            e.0 += amount;
            e.1 += 1;
            let low = method.to_lowercase();
            if low.contains("zelle") {
                e.2 += amount;
            } else if low.contains("cash") || low.contains("efectivo") {
                e.3 += amount;
            } else if low.contains("card") || low.contains("tarjeta") || low.contains("debit") || low.contains("credit") {
                e.4 += amount;
            } else {
                e.5 += amount;
            }
        }
    }

    let mut out = Vec::with_capacity(map.len());
    for (month, (total_collected, payments_count, zelle_amount, cash_amount, card_amount, other_amount)) in map {
        let expected_amount = expected_revenue_pg(&state.db, &month).await?;
        out.push(MonthlyRevenueDto {
            month,
            total_collected,
            expected_amount,
            payments_count,
            zelle_amount,
            cash_amount,
            card_amount,
            other_amount,
        });
    }
    Ok(Json(out))
}

async fn monthly_report(
    State(state): State<AppState>,
    AuthUser(_claims): AuthUser,
    Path(month): Path<String>,
) -> Result<Json<MonthlyFinancialReportDto>, ApiError> {
    let rows: Vec<(i64, String, String, String, String, f64, String, String, String)> = sqlx::query_as(
        "SELECT p.id, p.payment_date, p.deal_id,
                COALESCE(d.buyer_name, 'Cliente No Identificado'),
                COALESCE(d.vehicle_desc, 'Sin vehículo asignado'),
                p.amount, p.payment_method, COALESCE(p.reference, ''), COALESCE(p.payer_name, '')
         FROM payments p LEFT JOIN deals d ON p.deal_id = d.deal_id
         ORDER BY p.payment_date DESC, p.id DESC",
    )
    .fetch_all(&state.db)
    .await?;

    let mut payments = Vec::new();
    let (mut total_collected, mut zelle_total, mut cash_total, mut card_total, mut other_total) =
        (0.0, 0.0, 0.0, 0.0, 0.0);

    for r in rows {
        if extract_year_month(&r.1).as_deref() == Some(month.as_str()) {
            total_collected += r.5;
            let low = r.6.to_lowercase();
            if low.contains("zelle") {
                zelle_total += r.5;
            } else if low.contains("cash") || low.contains("efectivo") {
                cash_total += r.5;
            } else if low.contains("card") || low.contains("tarjeta") || low.contains("debit") || low.contains("credit") {
                card_total += r.5;
            } else {
                other_total += r.5;
            }
            payments.push(PaymentReportItemDto {
                payment_id: r.0,
                payment_date: r.1,
                deal_id: r.2,
                buyer_name: r.3,
                vehicle_desc: r.4,
                amount: r.5,
                payment_method: r.6,
                reference: r.7,
                payer_name: r.8,
            });
        }
    }

    Ok(Json(MonthlyFinancialReportDto {
        month,
        generated_at: Utc::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        dealership_name: DEALERSHIP_NAME.to_string(),
        dealership_address: DEALERSHIP_ADDRESS.to_string(),
        dealership_phone: DEALERSHIP_PHONE.to_string(),
        total_collected,
        payments_count: payments.len(),
        zelle_total,
        cash_total,
        card_total,
        other_total,
        payments,
    }))
}

async fn create_bulk_pkg(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Json(p): Json<CreateBulkPackagePayload>,
) -> Result<Json<BulkPackage>, ApiError> {
    require_write(&claims)?;
    if p.name.trim().is_empty() || p.agency_name.trim().is_empty() {
        return Err(ApiError::BadRequest("El nombre del paquete y la agencia son obligatorios.".to_string()));
    }
    let row: (i64, String, String, String, Option<String>, DateTime<Utc>) = sqlx::query_as(
        "INSERT INTO bulk_packages (name, agency_name, notes, status) VALUES ($1, $2, $3, 'Active')
         RETURNING id, name, agency_name, status, notes, created_at",
    )
    .bind(p.name.trim())
    .bind(p.agency_name.trim())
    .bind(&p.notes)
    .fetch_one(&state.db)
    .await?;

    Ok(Json(BulkPackage {
        id: row.0,
        name: row.1,
        agency_name: row.2,
        status: row.3,
        notes: row.4,
        created_at: row.5.to_rfc3339(),
    }))
}

async fn list_bulk_pkgs(
    State(state): State<AppState>,
    AuthUser(_claims): AuthUser,
) -> Result<Json<Vec<BulkPackageSummaryDto>>, ApiError> {
    let pkgs: Vec<(i64, String, String, String, Option<String>, DateTime<Utc>)> = sqlx::query_as(
        "SELECT id, name, agency_name, status, notes, created_at FROM bulk_packages ORDER BY id DESC",
    )
    .fetch_all(&state.db)
    .await?;

    let mut out = Vec::with_capacity(pkgs.len());
    for (id, name, agency_name, status, notes, created_at) in pkgs {
        let rows: Vec<(
            i64, i64, String, String, String, f64, f64, f64, String,
            DateTime<Utc>, Option<DateTime<Utc>>, Option<f64>, Option<String>,
        )> = sqlx::query_as(
            "SELECT a.id, a.package_id, a.deal_id, d.buyer_name, d.vehicle_desc,
                    a.original_debt, a.agreed_amount, a.agreed_percentage, a.status,
                    a.assigned_at, a.reverted_at, a.refund_amount, a.notes
             FROM bulk_deal_assignments a JOIN deals d ON a.deal_id = d.deal_id
             WHERE a.package_id = $1 ORDER BY a.id ASC",
        )
        .bind(id)
        .fetch_all(&state.db)
        .await?;

        let deals: Vec<BulkDealAssignment> = rows
            .into_iter()
            .map(|r| BulkDealAssignment {
                id: r.0,
                package_id: r.1,
                deal_id: r.2,
                buyer_name: r.3,
                vehicle_desc: r.4,
                original_debt: r.5,
                agreed_amount: r.6,
                agreed_percentage: r.7,
                status: r.8,
                assigned_at: r.9.to_rfc3339(),
                reverted_at: r.10.map(|dt| dt.to_rfc3339()),
                refund_amount: r.11,
                notes: r.12,
            })
            .collect();

        let total_deals = deals.len();
        let active_deals = deals.iter().filter(|a| a.status == "Active").count();
        let reverted_deals = deals.iter().filter(|a| a.status == "Reverted").count();
        let total_debt = deals.iter().map(|a| a.original_debt).sum();
        let total_agreed_amount = deals.iter().map(|a| a.agreed_amount).sum();
        let total_refunded_amount = deals
            .iter()
            .filter(|a| a.status == "Reverted")
            .map(|a| a.refund_amount.unwrap_or(a.agreed_amount))
            .sum();

        out.push(BulkPackageSummaryDto {
            id,
            name,
            agency_name,
            status,
            notes,
            created_at: created_at.to_rfc3339(),
            total_deals,
            active_deals,
            reverted_deals,
            total_debt,
            total_agreed_amount,
            total_refunded_amount,
            deals,
        });
    }
    Ok(Json(out))
}

async fn assign_to_bulk(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Json(p): Json<AssignDealToBulkPayload>,
) -> Result<Json<BulkDealAssignment>, ApiError> {
    require_write(&claims)?;
    if p.agreed_amount < 0.0 {
        return Err(ApiError::BadRequest("El monto pactado no puede ser negativo.".to_string()));
    }
    let mut tx = state.db.begin().await?;

    let (buyer_name, vehicle_desc, original_debt): (String, String, f64) = sqlx::query_as(
        "SELECT buyer_name, vehicle_desc, total_balance FROM deals WHERE deal_id = $1",
    )
    .bind(&p.deal_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ApiError::NotFound("Contrato no encontrado.".to_string()))?;

    let (pkg_name, agency_name): (String, String) =
        sqlx::query_as("SELECT name, agency_name FROM bulk_packages WHERE id = $1")
            .bind(p.package_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| ApiError::NotFound("Paquete Bulk no encontrado.".to_string()))?;

    sqlx::query("UPDATE bulk_deal_assignments SET status = 'Replaced' WHERE deal_id = $1 AND status = 'Active'")
        .bind(&p.deal_id)
        .execute(&mut *tx)
        .await?;

    let (assignment_id, assigned_at): (i64, DateTime<Utc>) = sqlx::query_as(
        "INSERT INTO bulk_deal_assignments (package_id, deal_id, original_debt, agreed_amount, agreed_percentage, status, notes)
         VALUES ($1,$2,$3,$4,$5,'Active',$6) RETURNING id, assigned_at",
    )
    .bind(p.package_id)
    .bind(&p.deal_id)
    .bind(original_debt)
    .bind(p.agreed_amount)
    .bind(p.agreed_percentage)
    .bind(&p.notes)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query("UPDATE deals SET status = 'BULK', updated_at = NOW() WHERE deal_id = $1")
        .bind(&p.deal_id)
        .execute(&mut *tx)
        .await?;

    let note = format!(
        "📦 Asignada a paquete Bulk: '{}' ({}) por ${:.2} ({:.1}%).",
        pkg_name, agency_name, p.agreed_amount, p.agreed_percentage
    );
    sqlx::query("INSERT INTO arrangements (deal_id, status, note, created_by) VALUES ($1, 'BulkAssigned', $2, $3)")
        .bind(&p.deal_id)
        .bind(note)
        .bind(claims.sub)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;

    Ok(Json(BulkDealAssignment {
        id: assignment_id,
        package_id: p.package_id,
        deal_id: p.deal_id,
        buyer_name,
        vehicle_desc,
        original_debt,
        agreed_amount: p.agreed_amount,
        agreed_percentage: p.agreed_percentage,
        status: "Active".to_string(),
        assigned_at: assigned_at.to_rfc3339(),
        reverted_at: None,
        refund_amount: None,
        notes: p.notes,
    }))
}

async fn revert_bulk(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    Path(deal_id): Path<String>,
    Json(p): Json<RevertBulkPayload>,
) -> Result<Json<RevertBulkDealResultDto>, ApiError> {
    require_write(&claims)?;
    let mut tx = state.db.begin().await?;

    let (assignment_id, agreed_amount, pkg_id): (i64, f64, i64) = sqlx::query_as(
        "SELECT id, agreed_amount, package_id FROM bulk_deal_assignments
         WHERE deal_id = $1 AND status = 'Active' ORDER BY id DESC LIMIT 1",
    )
    .bind(&deal_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ApiError::NotFound("No hay asignación activa en Bulk para esta cuenta.".to_string()))?;

    let (buyer_name, due_amount): (String, f64) =
        sqlx::query_as("SELECT buyer_name, due_amount FROM deals WHERE deal_id = $1")
            .bind(&deal_id)
            .fetch_one(&mut *tx)
            .await?;

    let agency_name: String = sqlx::query_scalar("SELECT agency_name FROM bulk_packages WHERE id = $1")
        .bind(pkg_id)
        .fetch_optional(&mut *tx)
        .await?
        .unwrap_or_else(|| "Agencia Externa".to_string());

    let reverted_at: DateTime<Utc> = sqlx::query_scalar(
        "UPDATE bulk_deal_assignments SET status = 'Reverted', reverted_at = NOW(), refund_amount = $1
         WHERE id = $2 RETURNING reverted_at",
    )
    .bind(agreed_amount)
    .bind(assignment_id)
    .fetch_one(&mut *tx)
    .await?;

    let st = if due_amount > 0.001 { "DELINQUENT" } else { "ACTIVE" };
    sqlx::query("UPDATE deals SET status = $1, updated_at = NOW() WHERE deal_id = $2")
        .bind(st)
        .bind(&deal_id)
        .execute(&mut *tx)
        .await?;

    let extra = p
        .notes
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|s| format!(" (Motivo: {})", s.trim()))
        .unwrap_or_default();
    let note = format!(
        "⚠️ Cuenta REVERTIDA de Bulk (Buy-Back). Reintegro obligatorio a {}: ${:.2}{}",
        agency_name, agreed_amount, extra
    );
    sqlx::query("INSERT INTO arrangements (deal_id, status, note, created_by) VALUES ($1, 'BulkReverted', $2, $3)")
        .bind(&deal_id)
        .bind(note)
        .bind(claims.sub)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;

    Ok(Json(RevertBulkDealResultDto {
        assignment_id,
        deal_id,
        buyer_name,
        refund_amount: agreed_amount,
        reverted_at: reverted_at.to_rfc3339(),
        message: format!("Cuenta revertida con éxito. Monto a reintegrar a la agencia: ${:.2}", agreed_amount),
    }))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/financial/revenue-history", get(revenue_history))
        .route("/financial/monthly-report/{month}", get(monthly_report))
        .route("/bulk/packages", get(list_bulk_pkgs).post(create_bulk_pkg))
        .route("/bulk/assign", post(assign_to_bulk))
        .route("/bulk/deals/{deal_id}/revert", post(revert_bulk))
}
