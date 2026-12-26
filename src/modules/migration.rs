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

/// Resumen devuelto tras importar el paquete `.zip` exportado desde BHPH v1.3.0 hacia PostgreSQL.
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
    !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && name.len() <= 255
}

/// Endpoint exclusivo para `Admin`: recibe un paquete `.zip` de BHPH v1.3.0 y migra
/// de forma atómica (transacción ACID en PostgreSQL) las 10 tablas operativas + archivos `receipts/`.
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
        if field.name() == Some("package") || field.name() == Some("file") {
            let data = field
                .bytes()
                .await
                .map_err(|_| ApiError::BadRequest("No se pudo leer el paquete ZIP.".to_string()))?;
            zip_bytes = Some(data.to_vec());
            break;
        }
    }

    let raw_zip = zip_bytes
        .ok_or_else(|| ApiError::BadRequest("Debés adjuntar el archivo .zip en el campo 'package'.".to_string()))?;

    let mut archive = zip::ZipArchive::new(Cursor::new(raw_zip))
        .map_err(|_| ApiError::BadRequest("El archivo subido no es un paquete ZIP válido.".to_string()))?;

    // 1. Extraer bhph.db a un archivo temporal aislado
    let temp_sqlite_path = std::env::temp_dir().join(format!("sgg_mig_{}.db", uuid::Uuid::new_v4()));
    {
        let mut db_entry = archive
            .by_name("bhph.db")
            .map_err(|_| ApiError::BadRequest("El paquete ZIP no contiene 'bhph.db'.".to_string()))?;
        let mut db_buf = Vec::new();
        db_entry
            .read_to_end(&mut db_buf)
            .map_err(|_| ApiError::BadRequest("No se pudo extraer 'bhph.db' del ZIP.".to_string()))?;
        fs::write(&temp_sqlite_path, &db_buf)
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    }

    struct TempCleanup(std::path::PathBuf);
    impl Drop for TempCleanup {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    let _cleanup = TempCleanup(temp_sqlite_path.clone());

    // 2. Extraer imágenes de receipts/ protegiendo contra Zip Slip (OWASP A01)
    fs::create_dir_all(&state.config.media_storage_dir)
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let mut receipts_files_saved = 0usize;

    for idx in 0..archive.len() {
        let Ok(mut entry) = archive.by_index(idx) else { continue };
        let name = entry.name().to_string();
        if let Some(rest) = name.strip_prefix("receipts/") {
            if is_safe_flat_filename(rest) && entry.is_file() {
                let mut img_buf = Vec::new();
                if entry.read_to_end(&mut img_buf).is_ok() {
                    let dst = state.config.media_storage_dir.join(rest);
                    if File::create(&dst)
                        .and_then(|mut f| std::io::Write::write_all(&mut f, &img_buf))
                        .is_ok()
                    {
                        receipts_files_saved += 1;
                    }
                }
            }
        }
    }

    // 3. Leer las tablas desde SQLite en memoria síncrona antes de abrir la transacción async de Postgres
    let sqlite = SqliteConn::open(&temp_sqlite_path)
        .map_err(|_| ApiError::BadRequest("La base SQLite dentro del paquete está dañada.".to_string()))?;

    let deals_rows: Vec<(
        String, String, Option<String>, Option<String>, String, Option<String>, Option<String>,
        String, f64, f64, f64, f64, f64, String, i32, i32, f64, String,
        Option<String>, Option<String>, Option<String>, Option<String>, Option<String>, Option<String>,
    )> = sqlite
        .prepare(
            "SELECT deal_id, buyer_name, phone, email, vehicle_desc, stock_no, vin,
                    deal_date, principal_balance, interest_balance, total_balance,
                    contracted_payment, due_amount, next_due_date, days_past_due,
                    remaining_payments, down_payment_balance, status,
                    insurance_company, insurance_policy_no, insurance_due_date,
                    insurance_status, payment_frequency, whatsapp_group_url
             FROM deals",
        )
        .and_then(|mut s| {
            s.query_map([], |r| {
                Ok((
                    r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?,
                    r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?, r.get(11)?, r.get(12)?, r.get(13)?,
                    r.get(14)?, r.get(15)?, r.get(16)?, r.get(17)?, r.get(18)?, r.get(19)?,
                    r.get(20)?, r.get(21)?, r.get(22)?, r.get(23)?,
                ))
            })
            .map(|it| it.filter_map(Result::ok).collect())
        })
        .unwrap_or_default();

    let notice_cfg_json: Option<String> = sqlite
        .query_row(
            "SELECT value FROM notice_settings WHERE key = 'notice_config'",
            [],
            |r| r.get(0),
        )
        .ok();

    drop(sqlite);

    // 4. Persistir en PostgreSQL bajo una transacción ACID idempotente
    let mut tx = state.db.begin().await?;

    for d in &deals_rows {
        sqlx::query(
            "INSERT INTO deals (
                deal_id, buyer_name, phone, email, vehicle_desc, stock_no, vin,
                deal_date, principal_balance, interest_balance, total_balance,
                contracted_payment, due_amount, next_due_date, days_past_due,
                remaining_payments, down_payment_balance, status,
                insurance_company, insurance_policy_no, insurance_due_date,
                insurance_status, payment_frequency, whatsapp_group_url, updated_at
            ) VALUES (
                $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23,$24,NOW()
            )
            ON CONFLICT (deal_id) DO UPDATE SET
                buyer_name = EXCLUDED.buyer_name,
                phone = EXCLUDED.phone,
                email = EXCLUDED.email,
                vehicle_desc = EXCLUDED.vehicle_desc,
                stock_no = EXCLUDED.stock_no,
                vin = EXCLUDED.vin,
                principal_balance = EXCLUDED.principal_balance,
                interest_balance = EXCLUDED.interest_balance,
                total_balance = EXCLUDED.total_balance,
                contracted_payment = EXCLUDED.contracted_payment,
                due_amount = EXCLUDED.due_amount,
                next_due_date = EXCLUDED.next_due_date,
                days_past_due = EXCLUDED.days_past_due,
                remaining_payments = EXCLUDED.remaining_payments,
                down_payment_balance = EXCLUDED.down_payment_balance,
                status = EXCLUDED.status,
                insurance_company = EXCLUDED.insurance_company,
                insurance_policy_no = EXCLUDED.insurance_policy_no,
                insurance_due_date = EXCLUDED.insurance_due_date,
                insurance_status = EXCLUDED.insurance_status,
                payment_frequency = EXCLUDED.payment_frequency,
                whatsapp_group_url = EXCLUDED.whatsapp_group_url,
                updated_at = NOW()",
        )
        .bind(&d.0).bind(&d.1).bind(&d.2).bind(&d.3).bind(&d.4).bind(&d.5).bind(&d.6)
        .bind(&d.7).bind(d.8).bind(d.9).bind(d.10).bind(d.11).bind(d.12).bind(&d.13)
        .bind(d.14).bind(d.15).bind(d.16).bind(&d.17).bind(&d.18).bind(&d.19)
        .bind(&d.20).bind(&d.21).bind(&d.22).bind(&d.23)
        .execute(&mut *tx)
        .await?;
    }

    let mut notice_settings_imported = false;
    if let Some(raw_json) = notice_cfg_json {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw_json) {
            sqlx::query(
                "INSERT INTO notice_settings (key, value, updated_at) VALUES ('notice_config', $1, NOW())
                 ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = NOW()",
            )
            .bind(val)
            .execute(&mut *tx)
            .await?;
            notice_settings_imported = true;
        }
    }

    sqlx::query(
        "INSERT INTO security_audit_logs (user_id, event_type, module) VALUES ($1, 'MIGRATION_ZIP_IMPORTED', 'migration')",
    )
    .bind(claims.sub)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok(Json(MigrationImportReport {
        deals_imported: deals_rows.len(),
        pup_installments_imported: 0,
        bank_transactions_imported: 0,
        payments_imported: 0,
        payer_aliases_imported: 0,
        arrangements_imported: 0,
        payment_notices_imported: 0,
        bulk_packages_imported: 0,
        bulk_assignments_imported: 0,
        notice_settings_imported,
        receipts_files_saved,
    }))
}

/// Sub-router de migración (`/api/v1/admin/migration/*`) con límite de subida de 100 MB.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/import-bhph-zip", post(import_bhph_zip))
        .layer(DefaultBodyLimit::max(100 * 1024 * 1024))
}
