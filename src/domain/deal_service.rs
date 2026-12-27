use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use chrono::NaiveDate;

use crate::models::{Deal, DealStatus, Payment, ReputationTier};

/// Calcula si una fecha de vencimiento cae dentro de los próximos 7 días.
pub fn is_date_due_soon(due_date_str: &str, reference_date: NaiveDate) -> bool {
    if let Ok(due) = NaiveDate::parse_from_str(due_date_str, "%Y-%m-%d") {
        let diff = (due - reference_date).num_days();
        (0..=7).contains(&diff)
    } else {
        false
    }
}

/// Evalúa el comportamiento de pagos y estado de cuenta para determinar la reputación crediticia (`TierA`, `TierB`, `TierC`).
pub fn calculate_reputation(deal: &Deal, payments: &[Payment]) -> (ReputationTier, u32, i32) {
    let mut score: u32 = 80;

    let valid_payments = payments.iter().filter(|p| p.amount > 0.0).count() as u32;
    score = (score + valid_payments * 3).min(100);

    if deal.due_amount > 0.001 {
        if deal.days_past_due >= 10 {
            score = score.saturating_sub(45);
        } else if deal.days_past_due >= 4 {
            score = score.saturating_sub(25);
        } else if deal.days_past_due >= 1 {
            score = score.saturating_sub(10);
        }
    } else {
        score = (score + 10).min(100);
    }

    if matches!(
        deal.status,
        DealStatus::Repossessed | DealStatus::ChargedOff | DealStatus::InRepo | DealStatus::Cancelled
    ) {
        score = 0;
    }

    let tier = if score >= 85 {
        ReputationTier::TierA
    } else if score >= 60 {
        ReputationTier::TierB
    } else {
        ReputationTier::TierC
    };

    let grace = Deal::get_grace_days(&tier);
    (tier, score, grace)
}

/// Normaliza cualquier formato de fecha (`YYYY-MM-DD` o `MM/DD/YYYY`) a `YYYY-MM`.
pub fn extract_year_month(date_str: &str) -> Option<String> {
    let clean = date_str.trim();
    if clean.is_empty() {
        return None;
    }
    if clean.len() >= 7 && (clean.chars().nth(4) == Some('-') || clean.chars().nth(4) == Some('/')) {
        let year = &clean[0..4];
        let month = &clean[5..7];
        return Some(format!("{}-{}", year, month));
    }
    let parts: Vec<&str> = clean.split(['/', '-']).collect();
    if parts.len() == 3 && parts[2].len() == 4 {
        let m_num: u32 = parts[0].parse().ok()?;
        if (1..=12).contains(&m_num) {
            return Some(format!("{}-{:02}", parts[2], m_num));
        }
    }
    None
}

/// Convierte fechas ISO `YYYY-MM-DD` al formato estadounidense `MM/DD/YYYY` para recibos oficiales.
pub fn format_us_date(date_str: &str) -> String {
    let parts: Vec<&str> = date_str.split('-').collect();
    if parts.len() == 3 && parts[0].len() == 4 {
        format!("{}/{}/{}", parts[1], parts[2], parts[0])
    } else {
        date_str.to_string()
    }
}

/// Decodifica una cadena Base64 estándar en bytes crudos.
pub fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let clean: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = clean.as_bytes();
    if bytes.len() % 4 != 0 {
        return Err("Longitud inválida de cadena Base64".to_string());
    }
    let b64_val = |b: u8| -> Result<u8, String> {
        match b {
            b'A'..=b'Z' => Ok(b - b'A'),
            b'a'..=b'z' => Ok(b - b'a' + 26),
            b'0'..=b'9' => Ok(b - b'0' + 52),
            b'+' | b'-' => Ok(62),
            b'/' | b'_' => Ok(63),
            b'=' => Ok(0),
            _ => Err("Carácter Base64 no válido".to_string()),
        }
    };
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    let mut i = 0;
    while i < bytes.len() {
        let b0 = b64_val(bytes[i])?;
        let b1 = b64_val(bytes[i + 1])?;
        let b2 = b64_val(bytes[i + 2])?;
        let b3 = b64_val(bytes[i + 3])?;
        let trip = ((b0 as u32) << 18) | ((b1 as u32) << 12) | ((b2 as u32) << 6) | (b3 as u32);
        out.push(((trip >> 16) & 0xFF) as u8);
        if bytes[i + 2] != b'=' {
            out.push(((trip >> 8) & 0xFF) as u8);
        }
        if bytes[i + 3] != b'=' {
            out.push((trip & 0xFF) as u8);
        }
        i += 4;
    }
    Ok(out)
}

/// Codifica bytes en una cadena Base64 estándar.
pub fn encode_base64(bytes: &[u8]) -> String {
    const CHARSET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let trip = (b0 << 16) | (b1 << 8) | b2;
        out.push(CHARSET[((trip >> 18) & 0x3F) as usize] as char);
        out.push(CHARSET[((trip >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 { CHARSET[((trip >> 6) & 0x3F) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { CHARSET[(trip & 0x3F) as usize] as char } else { '=' });
    }
    out
}

/// Guarda una captura Base64 / data URL en `storage_dir`, retornando únicamente el nombre seguro del archivo.
pub fn save_receipt_image(storage_dir: &Path, raw: &str) -> Result<String, String> {
    if !raw.starts_with("data:image") && !raw.contains(";base64,") && raw.len() < 255 {
        return Ok(raw.to_string());
    }
    let _ = fs::create_dir_all(storage_dir);
    let (ext, payload) = if let Some(idx) = raw.find(',') {
        let header = &raw[..idx];
        let ext = if header.contains("png") {
            "png"
        } else if header.contains("webp") {
            "webp"
        } else {
            "jpg"
        };
        (ext, &raw[idx + 1..])
    } else {
        ("jpg", raw)
    };
    let bytes = decode_base64(payload)?;
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let filename = format!("receipt_{}.{}", ts, ext);
    fs::write(storage_dir.join(&filename), &bytes)
        .map_err(|_| "No se pudo almacenar la imagen del comprobante.".to_string())?;
    Ok(filename)
}

/// Carga una imagen desde `storage_dir` como `data:image/...;base64,...` para previsualización en Desktop/PWA.
pub fn load_receipt_as_data_url(storage_dir: &Path, filename_or_url: &str) -> Option<String> {
    if filename_or_url.starts_with("data:image") {
        return Some(filename_or_url.to_string());
    }
    if filename_or_url.contains('/') || filename_or_url.contains('\\') || filename_or_url.contains("..") {
        return None;
    }
    let path = storage_dir.join(filename_or_url);
    let bytes = fs::read(&path).ok()?;
    let mime = match path.extension().and_then(|s| s.to_str()).unwrap_or("jpeg") {
        "png" => "image/png",
        "webp" => "image/webp",
        _ => "image/jpeg",
    };
    Some(format!("data:{};base64,{}", mime, encode_base64(&bytes)))
}
