use std::fs::{self, File};
use std::io::{Cursor, Read};
use axum::{
    extract::{DefaultBodyLimit, Multipart, State},
    routing::post,
    Json, Router,
};
use rusqlite::Connection as SqliteConn;
use serde::Serialize;

use crate::{auth::AuthUser, error::ApiError, state::AppState};

/// Resumen devuelto tras importar el paquete `.zip` completo de BHPH v1.3.0 hacia PostgreSQL.
#[derive(Debug, Serialize)]
pub struct MigrationImportReport {
    pub deals_imported: usize,
    pub pup_installments_imported: usize,
    pub bank_transactions_imported: usize,
    pub payments_imported: usize,
    pub payer_aliases_imported: usize,
    pub arrangements_imported: usize,
    pub payment_notices_imported: usize,
    pub bulk_packages_imported: usize,
    pub bulk_assignments_imported: usize,
    pub notice_settings_imported: bool,
    pub receipts_files_saved: usize,
}

fn is_safe_flat_filename(name: &str) -> bool {
    !name.is_empty() && !name.contains('/') && !name.contains('\\') && !name.contains("..") && name.len() <= 255
}

fn query_vec<T, F>(conn: &SqliteConn, sql: &str, map_fn: F) -> Vec<T>
where
    F: FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
{
    conn.prepare(sql)
        .and_then(|mut s| s.query_map([], map_fn).map(|it| it.filter_map(Result::ok).collect()))
        .unwrap_or_default()
}

/// Importa las 10 tablas operativas de BHPH + archivos `receipts/` y realinea secuencias `BIGSERIAL`.
async fn import_bhph_zip(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    mut multipart: Multipart,
) -> Result<Json<MigrationImportReport>, ApiError> {
    if !claims.role.is_admin() {
        return Err(ApiError::Forbidden);
    }

    let mut zip_bytes: Option<Vec<u8>> = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|_| ApiError::BadRequest("Archivo multipart inválido.".to_string()))?
    {
        if matches!(field.name(), Some("package" | "file")) {
            let data = field
                .bytes()
                .await
                .map_err(|_| ApiError::BadRequest("No se pudo leer el paquete ZIP.".to_string()))?;
            zip_bytes = Some(data.to_vec());
            break;
        }
    }

    let raw_zip = zip_bytes.ok_or_else(|| ApiError::BadRequest("Debés adjuntar el archivo .zip.".to_string()))?;
    let mut archive = zip::ZipArchive::new(Cursor::new(raw_zip))
        .map_err(|_| ApiError::BadRequest("El archivo subido no es un paquete ZIP válido.".to_string()))?;

    let temp_sqlite_path = std::env::temp_dir().join(format!("sgg_mig_{}.db", uuid::Uuid::new_v4()));
    {
        let mut db_entry = archive
            .by_name("bhph.db")
            .map_err(|_| ApiError::BadRequest("El paquete ZIP no contiene 'bhph.db'.".to_string()))?;
        let mut db_buf = Vec::new();
        db_entry.read_to_end(&mut db_buf).map_err(|_| ApiError::BadRequest("Error leyendo 'bhph.db'.".to_string()))?;
        fs::write(&temp_sqlite_path, &db_buf).map_err(|e| ApiError::Internal(e.to_string()))?;
    }
    struct TempCleanup(std::path::PathBuf);
    impl Drop for TempCleanup {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    let _cleanup = TempCleanup(temp_sqlite_path.clone());

    fs::create_dir_all(&state.config.media_storage_dir).map_err(|e| ApiError::Internal(e.to_string()))?;
    let mut receipts_files_saved = 0usize;
    for idx in 0..archive.len() {
        let Ok(mut entry) = archive.by_index(idx) else { continue };
        let name = entry.name().to_string();
        if let Some(rest) = name.strip_prefix("receipts/") {
            if is_safe_flat_filename(rest) && entry.is_file() {
                let mut img_buf = Vec::new();
                if entry.read_to_end(&mut img_buf).is_ok()
                    && File::create(state.config.media_storage_dir.join(rest))
                        .and_then(|mut f| std::io::Write::write_all(&mut f, &img_buf))
                        .is_ok()
                {
                    receipts_files_saved += 1;
                }
            }
        }
    }

    // Lectura completa de las 10 tablas en memoria antes de abrir la transacción async de Postgres
    let sqlite = SqliteConn::open(&temp_sqlite_path)
        .map_err(|_| ApiError::BadRequest("La base SQLite del paquete está dañada.".to_string()))?;

    let deals = query_vec(
        &sqlite,
        "SELECT deal_id, buyer_name, phone, email, vehicle_desc, stock_no, vin, deal_date,
                principal_balance, interest_balance, total_balance, contracted_payment, due_amount,
                next_due_date, days_past_due, remaining_payments, down_payment_balance, status,
                insurance_company, insurance_policy_no, insurance_due_date, insurance_status,
                payment_frequency, whatsapp_group_url FROM deals",
        |r| {
            Ok((
                r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?, r.get::<_, String>(4)?, r.get::<_, Option<String>>(5)?,
                r.get::<_, Option<String>>(6)?, r.get::<_, String>(7)?, r.get::<_, f64>(8)?,
                r.get::<_, f64>(9)?, r.get::<_, f64>(10)?, r.get::<_, f64>(11)?, r.get::<_, f64>(12)?,
                r.get::<_, String>(13)?, r.get::<_, i32>(14)?, r.get::<_, i32>(15)?, r.get::<_, f64>(16)?,
                r.get::<_, String>(17)?, r.get::<_, Option<String>>(18)?, r.get::<_, Option<String>>(19)?,
                r.get::<_, Option<String>>(20)?, r.get::<_, Option<String>>(21)?,
                r.get::<_, Option<String>>(22)?, r.get::<_, Option<String>>(23)?,
            ))
        },
    );

    let pups = query_vec(
        &sqlite,
        "SELECT id, deal_id, sequence_num, due_date, amount, tag_amount, description, installment_type, is_paid, paid_date FROM pup_installments",
        |r| {
            Ok((
                r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i32>(2)?, r.get::<_, String>(3)?,
                r.get::<_, f64>(4)?, r.get::<_, f64>(5)?, r.get::<_, String>(6)?, r.get::<_, String>(7)?,
                r.get::<_, i32>(8)? != 0, r.get::<_, Option<String>>(9)?,
            ))
        },
    );

    let bank_txs = query_vec(
        &sqlite,
        "SELECT id, posting_date, raw_description, amount, channel, extracted_payer_name, reference_code, matched_deal_id, match_score, status FROM bank_transactions",
        |r| {
            Ok((
                r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, f64>(3)?,
                r.get::<_, String>(4)?, r.get::<_, Option<String>>(5)?, r.get::<_, Option<String>>(6)?,
                r.get::<_, Option<String>>(7)?, r.get::<_, i32>(8)?, r.get::<_, String>(9)?,
            ))
        },
    );

    let payments = query_vec(
        &sqlite,
        "SELECT id, deal_id, bank_transaction_id, payment_date, amount, payment_method, reference, payer_name, receipt_issued FROM payments",
        |r| {
            Ok((
                r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<i64>>(2)?, r.get::<_, String>(3)?,
                r.get::<_, f64>(4)?, r.get::<_, String>(5)?, r.get::<_, String>(6)?, r.get::<_, String>(7)?,
                r.get::<_, i32>(8)? != 0,
            ))
        },
    );

    let aliases = query_vec(
        &sqlite,
        "SELECT id, deal_id, alias_name, notes FROM payer_aliases",
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, Option<String>>(3)?)),
    );

    let arrangements = query_vec(
        &sqlite,
        "SELECT id, deal_id, status, note, promise_date FROM arrangements",
        |r| {
            Ok((
                r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?,
                r.get::<_, String>(3)?, r.get::<_, Option<String>>(4)?,
            ))
        },
    );

    let notices = query_vec(
        &sqlite,
        "SELECT id, deal_id, amount, channel, payer_name, reference_note, notice_date, image_data, status, matched_bank_tx_id, payment_id FROM payment_notices",
        |r| {
            Ok((
                r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, f64>(2)?, r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?, r.get::<_, Option<String>>(5)?, r.get::<_, String>(6)?,
                r.get::<_, Option<String>>(7)?, r.get::<_, String>(8)?, r.get::<_, Option<i64>>(9)?,
                r.get::<_, Option<i64>>(10)?,
            ))
        },
    );

    let bulk_pkgs = query_vec(
        &sqlite,
        "SELECT id, name, agency_name, status, notes FROM bulk_packages",
        |r| {
            Ok((
                r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?,
                r.get::<_, String>(3)?, r.get::<_, Option<String>>(4)?,
            ))
        },
    );

    let bulk_assigns = query_vec(
        &sqlite,
        "SELECT id, package_id, deal_id, original_debt, agreed_amount, agreed_percentage, status, refund_amount, notes FROM bulk_deal_assignments",
        |r| {
            Ok((
                r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?, r.get::<_, f64>(3)?,
                r.get::<_, f64>(4)?, r.get::<_, f64>(5)?, r.get::<_, String>(6)?,
                r.get::<_, Option<f64>>(7)?, r.get::<_, Option<String>>(8)?,
            ))
        },
    );

    let notice_cfg_json: Option<String> = sqlite
        .query_row("SELECT value FROM notice_settings WHERE key = 'notice_config'", [], |r| r.get(0))
        .ok();
    drop(sqlite);

    let mut tx = state.db.begin().await?;

    for d in &deals {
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
                principal_balance=EXCLUDED.principal_balance, interest_balance=EXCLUDED.interest_balance,
                total_balance=EXCLUDED.total_balance, contracted_payment=EXCLUDED.contracted_payment,
                due_amount=EXCLUDED.due_amount, next_due_date=EXCLUDED.next_due_date,
                days_past_due=EXCLUDED.days_past_due, remaining_payments=EXCLUDED.remaining_payments,
                down_payment_balance=EXCLUDED.down_payment_balance, status=EXCLUDED.status,
                insurance_company=EXCLUDED.insurance_company, insurance_policy_no=EXCLUDED.insurance_policy_no,
                insurance_due_date=EXCLUDED.insurance_due_date, insurance_status=EXCLUDED.insurance_status,
                payment_frequency=EXCLUDED.payment_frequency, whatsapp_group_url=EXCLUDED.whatsapp_group_url,
                updated_at=NOW()",
        )
        .bind(&d.0).bind(&d.1).bind(&d.2).bind(&d.3).bind(&d.4).bind(&d.5).bind(&d.6).bind(&d.7)
        .bind(d.8).bind(d.9).bind(d.10).bind(d.11).bind(d.12).bind(&d.13).bind(d.14).bind(d.15)
        .bind(d.16).bind(&d.17).bind(&d.18).bind(&d.19).bind(&d.20).bind(&d.21).bind(&d.22).bind(&d.23)
        .execute(&mut *tx)
        .await?;
    }

    for p in &pups {
        sqlx::query(
            "INSERT INTO pup_installments (id, deal_id, sequence_num, due_date, amount, tag_amount, description, installment_type, is_paid, paid_date)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) ON CONFLICT (id) DO NOTHING",
        )
        .bind(p.0).bind(&p.1).bind(p.2).bind(&p.3).bind(p.4).bind(p.5).bind(&p.6).bind(&p.7).bind(p.8).bind(&p.9)
        .execute(&mut *tx).await?;
    }

    for bt in &bank_txs {
        sqlx::query(
            "INSERT INTO bank_transactions (id, posting_date, raw_description, amount, channel, extracted_payer_name, reference_code, matched_deal_id, match_score, status)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) ON CONFLICT DO NOTHING",
        )
        .bind(bt.0).bind(&bt.1).bind(&bt.2).bind(bt.3).bind(&bt.4).bind(&bt.5).bind(&bt.6).bind(&bt.7).bind(bt.8).bind(&bt.9)
        .execute(&mut *tx).await?;
    }

    for py in &payments {
        sqlx::query(
            "INSERT INTO payments (id, deal_id, bank_transaction_id, payment_date, amount, payment_method, reference, payer_name, receipt_issued)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9) ON CONFLICT (id) DO NOTHING",
        )
        .bind(py.0).bind(&py.1).bind(py.2).bind(&py.3).bind(py.4).bind(&py.5).bind(&py.6).bind(&py.7).bind(py.8)
        .execute(&mut *tx).await?;
    }

    for al in &aliases {
        sqlx::query(
            "INSERT INTO payer_aliases (id, deal_id, alias_name, notes) VALUES ($1,$2,$3,$4) ON CONFLICT DO NOTHING",
        )
        .bind(al.0).bind(&al.1).bind(&al.2).bind(&al.3)
        .execute(&mut *tx).await?;
    }

    for ar in &arrangements {
        sqlx::query(
            "INSERT INTO arrangements (id, deal_id, status, note, promise_date) VALUES ($1,$2,$3,$4,$5) ON CONFLICT (id) DO NOTHING",
        )
        .bind(ar.0).bind(&ar.1).bind(&ar.2).bind(&ar.3).bind(&ar.4)
        .execute(&mut *tx).await?;
    }

    for nt in &notices {
        sqlx::query(
            "INSERT INTO payment_notices (id, deal_id, amount, channel, payer_name, reference_note, notice_date, image_data, status, matched_bank_tx_id, payment_id)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11) ON CONFLICT (id) DO NOTHING",
        )
        .bind(nt.0).bind(&nt.1).bind(nt.2).bind(&nt.3).bind(&nt.4).bind(&nt.5).bind(&nt.6).bind(&nt.7).bind(&nt.8).bind(nt.9).bind(nt.10)
        .execute(&mut *tx).await?;
    }

    for bp in &bulk_pkgs {
        sqlx::query(
            "INSERT INTO bulk_packages (id, name, agency_name, status, notes) VALUES ($1,$2,$3,$4,$5) ON CONFLICT (id) DO NOTHING",
        )
        .bind(bp.0).bind(&bp.1).bind(&bp.2).bind(&bp.3).bind(&bp.4)
        .execute(&mut *tx).await?;
    }

    for ba in &bulk_assigns {
        sqlx::query(
            "INSERT INTO bulk_deal_assignments (id, package_id, deal_id, original_debt, agreed_amount, agreed_percentage, status, refund_amount, notes)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9) ON CONFLICT (id) DO NOTHING",
        )
        .bind(ba.0).bind(ba.1).bind(&ba.2).bind(ba.3).bind(ba.4).bind(ba.5).bind(&ba.6).bind(ba.7).bind(&ba.8)
        .execute(&mut *tx).await?;
    }

    let mut notice_settings_imported = false;
    if let Some(raw_json) = notice_cfg_json {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw_json) {
            sqlx::query(
                "INSERT INTO notice_settings (key, value, updated_at) VALUES ('notice_config', $1, NOW())
                 ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = NOW()",
            )
            .bind(val)
            .execute(&mut *tx).await?;
            notice_settings_imported = true;
        }
    }

    // Realinear secuencias BIGSERIAL de PostgreSQL para que próximos INSERT no colisionen con IDs migrados
    for tbl in [
        "pup_installments",
        "bank_transactions",
        "payments",
        "payer_aliases",
        "arrangements",
        "payment_notices",
        "bulk_packages",
        "bulk_deal_assignments",
    ] {
        let seq_sql = format!(
            "SELECT setval(pg_get_serial_sequence('{tbl}', 'id'), COALESCE((SELECT MAX(id) FROM {tbl}), 1), (SELECT COUNT(*) > 0 FROM {tbl}))"
        );
        sqlx::query(&seq_sql).execute(&mut *tx).await?;
    }

    sqlx::query("INSERT INTO security_audit_logs (user_id, event_type, module) VALUES ($1, 'MIGRATION_ZIP_IMPORTED', 'migration')")
        .bind(claims.sub)
        .execute(&mut *tx).await?;

    tx.commit().await?;

    Ok(Json(MigrationImportReport {
        deals_imported: deals.len(),
        pup_installments_imported: pups.len(),
        bank_transactions_imported: bank_txs.len(),
        payments_imported: payments.len(),
        payer_aliases_imported: aliases.len(),
        arrangements_imported: arrangements.len(),
        payment_notices_imported: notices.len(),
        bulk_packages_imported: bulk_pkgs.len(),
        bulk_assignments_imported: bulk_assigns.len(),
        notice_settings_imported,
        receipts_files_saved,
    }))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/import-bhph-zip", post(import_bhph_zip))
        .layer(DefaultBodyLimit::max(100 * 1024 * 1024))
}
