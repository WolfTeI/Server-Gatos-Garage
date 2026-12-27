use chrono::{DateTime, Utc};
use sqlx::PgPool;

use crate::{
    domain::{
        deal_service::{calculate_reputation, is_date_due_soon},
        match_engine::match_transaction,
    },
    error::ApiError,
    models::{
        ArrangementStatus, BankChannel, BankTransaction, Deal, DealStatus, EnrichedDealDto,
        InstallmentType, NoticeConfig, NoticeLevel, PayerAlias, Payment, PaymentArrangement,
        PupInstallment, ReconciliationStatus,
    },
};

pub fn parse_deal_status(raw: &str) -> DealStatus {
    match raw.to_uppercase().as_str() {
        "DELINQUENT" => DealStatus::Delinquent,
        "IN_REPO" | "INREPO" => DealStatus::InRepo,
        "REPOSSESSED" => DealStatus::Repossessed,
        "CHARGEDOFF" | "CHARGED_OFF" => DealStatus::ChargedOff,
        "PAIDOFF" | "PAID_OFF" => DealStatus::PaidOff,
        "CANCELLED" | "CANCELED" => DealStatus::Cancelled,
        "BULK" => DealStatus::Bulk,
        _ => DealStatus::Active,
    }
}

pub fn parse_bank_channel(raw: &str) -> BankChannel {
    match raw {
        "Zelle" => BankChannel::Zelle,
        "CashApp" => BankChannel::CashApp,
        "AtmDeposit" => BankChannel::AtmDeposit,
        "CardPaymentech" => BankChannel::CardPaymentech,
        "AchCollection" => BankChannel::AchCollection,
        "WireTransfer" => BankChannel::WireTransfer,
        _ => BankChannel::Other,
    }
}

pub fn parse_recon_status(raw: &str) -> ReconciliationStatus {
    match raw {
        "AutoMatch" => ReconciliationStatus::AutoMatch,
        "ProbableMatch" => ReconciliationStatus::ProbableMatch,
        "Applied" => ReconciliationStatus::Applied,
        "Ignored" => ReconciliationStatus::Ignored,
        "Reversed" => ReconciliationStatus::Reversed,
        _ => ReconciliationStatus::Unmatched,
    }
}

/// Fila cruda de la tabla `deals` (struct con `FromRow` porque las tuplas de sqlx soportan máx. 16 columnas).
#[derive(sqlx::FromRow)]
struct DealRow {
    deal_id: String,
    buyer_name: String,
    phone: Option<String>,
    email: Option<String>,
    vehicle_desc: String,
    stock_no: Option<String>,
    vin: Option<String>,
    deal_date: String,
    principal_balance: f64,
    interest_balance: f64,
    total_balance: f64,
    contracted_payment: f64,
    due_amount: f64,
    next_due_date: String,
    days_past_due: i32,
    remaining_payments: i32,
    down_payment_balance: f64,
    status: String,
    insurance_company: Option<String>,
    insurance_policy_no: Option<String>,
    insurance_due_date: Option<String>,
    insurance_status: Option<String>,
    payment_frequency: Option<String>,
    whatsapp_group_url: Option<String>,
}

/// Obtiene todos los `Deal` crudos desde PostgreSQL.
pub async fn fetch_all_deals_raw(db: &PgPool) -> Result<Vec<Deal>, ApiError> {
    let rows: Vec<DealRow> = sqlx::query_as(
        "SELECT deal_id, buyer_name, phone, email, vehicle_desc, stock_no, vin, deal_date,
                principal_balance, interest_balance, total_balance, contracted_payment, due_amount,
                next_due_date, days_past_due, remaining_payments, down_payment_balance, status,
                insurance_company, insurance_policy_no, insurance_due_date, insurance_status,
                payment_frequency, whatsapp_group_url
         FROM deals
         ORDER BY days_past_due DESC, next_due_date ASC",
    )
    .fetch_all(db)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| Deal {
            status: parse_deal_status(&r.status),
            deal_id: r.deal_id,
            buyer_name: r.buyer_name,
            phone: r.phone,
            email: r.email,
            vehicle_desc: r.vehicle_desc,
            stock_no: r.stock_no,
            vin: r.vin,
            deal_date: r.deal_date,
            principal_balance: r.principal_balance,
            interest_balance: r.interest_balance,
            total_balance: r.total_balance,
            contracted_payment: r.contracted_payment,
            due_amount: r.due_amount,
            next_due_date: r.next_due_date,
            days_past_due: r.days_past_due,
            remaining_payments: r.remaining_payments,
            down_payment_balance: r.down_payment_balance,
            insurance_company: r.insurance_company,
            insurance_policy_no: r.insurance_policy_no,
            insurance_due_date: r.insurance_due_date,
            insurance_status: r.insurance_status,
            payment_frequency: r.payment_frequency,
            whatsapp_group_url: r.whatsapp_group_url,
        })
        .collect())
}

/// Lee la configuración vigente de Notices desde PostgreSQL (`notice_settings`), con fallback seguro.
pub async fn load_notice_config(db: &PgPool) -> NoticeConfig {
    let val: Option<serde_json::Value> = sqlx::query_scalar(
        "SELECT value FROM notice_settings WHERE key = 'notice_config'",
    )
    .fetch_optional(db)
    .await
    .ok()
    .flatten();

    val.and_then(|v| serde_json::from_value::<NoticeConfig>(v).ok())
        .filter(|c| c.validate().is_ok())
        .unwrap_or_default()
}

/// Enriquece todos los contratos con reputación, PTP vigente y nivel de Notice en solo 3 consultas a PostgreSQL (sin N+1).
pub async fn fetch_enriched_deals(db: &PgPool) -> Result<Vec<EnrichedDealDto>, ApiError> {
    let deals = fetch_all_deals_raw(db).await?;
    let notice_config = load_notice_config(db).await;
    let today = Utc::now().date_naive();
    let today_str = today.format("%Y-%m-%d").to_string();

    let payment_rows: Vec<(i64, String, Option<i64>, String, f64, String, String, String, bool, DateTime<Utc>)> =
        sqlx::query_as(
            "SELECT id, deal_id, bank_transaction_id, payment_date, amount, payment_method, reference, payer_name, receipt_issued, created_at FROM payments",
        )
        .fetch_all(db)
        .await?;

    let mut payments_by_deal: std::collections::HashMap<String, Vec<Payment>> = std::collections::HashMap::new();
    for p in payment_rows {
        payments_by_deal.entry(p.1.clone()).or_default().push(Payment {
            id: Some(p.0),
            deal_id: p.1,
            bank_transaction_id: p.2,
            payment_date: p.3,
            amount: p.4,
            payment_method: p.5,
            reference: p.6,
            payer_name: p.7,
            receipt_issued: p.8,
            created_at: Some(p.9.to_rfc3339()),
        });
    }

    let arr_rows: Vec<(i64, String, String, String, Option<String>, DateTime<Utc>)> = sqlx::query_as(
        "SELECT DISTINCT ON (deal_id) id, deal_id, status, note, promise_date, created_at
         FROM arrangements
         WHERE status IN ('PaymentPromise', 'AgreementReached')
           AND promise_date IS NOT NULL
           AND promise_date >= $1
         ORDER BY deal_id, id DESC",
    )
    .bind(&today_str)
    .fetch_all(db)
    .await?;

    let mut active_arr_map: std::collections::HashMap<String, PaymentArrangement> = std::collections::HashMap::new();
    for a in arr_rows {
        let status = match a.2.as_str() {
            "AgreementReached" => ArrangementStatus::AgreementReached,
            _ => ArrangementStatus::PaymentPromise,
        };
        active_arr_map.insert(
            a.1.clone(),
            PaymentArrangement {
                id: Some(a.0),
                deal_id: a.1,
                status,
                note: a.3,
                promise_date: a.4,
                created_at: a.5.to_rfc3339(),
            },
        );
    }

    Ok(deals
        .into_iter()
        .map(|mut d| {
            if d.due_amount <= 0.001 {
                d.days_past_due = 0;
                if d.status == DealStatus::Delinquent {
                    d.status = DealStatus::Active;
                }
            }
            let pmts = payments_by_deal.get(&d.deal_id).map(Vec::as_slice).unwrap_or(&[]);
            let (reputation_tier, reputation_score, _) = calculate_reputation(&d, pmts);
            let grace_days = notice_config.grace_for(&reputation_tier);
            let notice_level = d.get_notice_level_with_config(&reputation_tier, &notice_config);
            let is_due_soon = notice_level == NoticeLevel::UpToDate && is_date_due_soon(&d.next_due_date, today);
            let active_arrangement = active_arr_map.remove(&d.deal_id);
            let client_display_name = d.buyer_name.clone();

            EnrichedDealDto {
                deal: d,
                notice_level,
                is_due_soon,
                active_arrangement,
                client_display_name,
                reputation_tier,
                reputation_score,
                grace_days,
            }
        })
        .collect())
}

pub async fn fetch_all_aliases(db: &PgPool) -> Result<Vec<PayerAlias>, ApiError> {
    let rows: Vec<(i64, String, String, Option<String>)> =
        sqlx::query_as("SELECT id, deal_id, alias_name, notes FROM payer_aliases")
            .fetch_all(db)
            .await?;
    Ok(rows
        .into_iter()
        .map(|(id, deal_id, alias_name, notes)| PayerAlias {
            id: Some(id),
            deal_id,
            alias_name,
            notes,
        })
        .collect())
}

/// Reevalúa transacciones bancarias no aplicadas tras importar nuevos Deals o Alias.
pub async fn rematch_pending_transactions(db: &PgPool) -> Result<usize, ApiError> {
    let deals = fetch_all_deals_raw(db).await?;
    let aliases = fetch_all_aliases(db).await?;
    let rows: Vec<(i64, String, String, f64, String, Option<String>, Option<String>, Option<String>, i32, String)> =
        sqlx::query_as(
            "SELECT id, posting_date, raw_description, amount, channel, extracted_payer_name, reference_code, matched_deal_id, match_score, status
             FROM bank_transactions WHERE status != 'Applied'",
        )
        .fetch_all(db)
        .await?;

    let mut updated = 0usize;
    for r in rows {
        let mut t = BankTransaction {
            id: Some(r.0),
            posting_date: r.1,
            raw_description: r.2,
            amount: r.3,
            channel: parse_bank_channel(&r.4),
            extracted_payer_name: r.5,
            reference_code: r.6,
            matched_deal_id: r.7.clone(),
            matched_buyer_name: None,
            match_score: r.8,
            status: parse_recon_status(&r.9),
            suggested_split: None,
            matched_notice_id: None,
            notice_note: None,
        };
        match_transaction(&mut t, &deals, &aliases);
        if t.matched_deal_id != r.7 || t.match_score != r.8 {
            sqlx::query("UPDATE bank_transactions SET matched_deal_id = $1, match_score = $2, status = $3 WHERE id = $4")
                .bind(&t.matched_deal_id)
                .bind(t.match_score)
                .bind(format!("{:?}", t.status))
                .bind(r.0)
                .execute(db)
                .await?;
            if t.matched_deal_id.is_some() {
                updated += 1;
            }
        }
    }
    Ok(updated)
}

pub fn map_pup_row(r: (i64, String, i32, String, f64, f64, String, String, bool, Option<String>)) -> PupInstallment {
    let installment_type = match r.7.as_str() {
        "DownPayment" => InstallmentType::DownPayment,
        "Monthly" => InstallmentType::Monthly,
        _ => InstallmentType::Pup,
    };
    PupInstallment {
        id: Some(r.0),
        deal_id: r.1,
        sequence_num: r.2,
        due_date: r.3,
        amount: r.4,
        tag_amount: r.5,
        description: r.6,
        installment_type,
        is_paid: r.8,
        paid_date: r.9,
    }
}
