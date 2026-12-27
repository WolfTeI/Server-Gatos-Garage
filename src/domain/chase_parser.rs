use regex::Regex;
use unicode_normalization::UnicodeNormalization;
use crate::models::{BankChannel, BankTransaction, ReconciliationStatus};

/// Normaliza un texto removiendo acentos, caracteres especiales y espacios redundantes
pub fn normalize_string(input: &str) -> String {
    input
        .nfd()
        .filter(|c| !matches!(*c, '\u{0300}'..='\u{036F}'))
        .collect::<String>()
        .to_uppercase()
        .trim()
        .to_string()
}

/// Limpia y convierte un valor monetario en string a f64
pub fn parse_currency(val: &str) -> f64 {
    let clean: String = val
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
        .collect();
    clean.parse::<f64>().unwrap_or(0.0)
}

/// Limpia y normaliza el nombre del pagador separando CamelCase y patrones pegados (ej: "WilliamFlores" -> "William Flores")
pub fn clean_payer_name(raw: &str) -> String {
    let re_deal_num = Regex::new(r"(?i)([a-z0-9])deal(\d+)").unwrap();
    let separated_deal = re_deal_num.replace_all(raw, "$1 $2");

    let re_camel = Regex::new(r"([a-z0-9])([A-Z])").unwrap();
    let separated_camel = re_camel.replace_all(&separated_deal, "$1 $2");

    let re_alpha_num = Regex::new(r"([A-Za-z])(\d)").unwrap();
    let separated_num = re_alpha_num.replace_all(&separated_camel, "$1 $2");

    separated_num.trim().to_string()
}

/// Extrae información estructurada a partir de una línea del extracto bancario de Chase
pub fn parse_chase_line(
    posting_date: &str,
    description: &str,
    amount_str: &str,
) -> Option<BankTransaction> {
    let parsed_amt = parse_currency(amount_str);
    let abs_amount = parsed_amt.abs();
    if abs_amount == 0.0 {
        return None;
    }

    let norm_desc = normalize_string(description);
    let mut channel = BankChannel::Other;
    let mut extracted_payer = None;
    let mut reference_code = None;
    let status = ReconciliationStatus::Unmatched;
    let is_debit_return = norm_desc.contains("DEBIT RETURN");

    if norm_desc.contains("ZELLE") {
        channel = BankChannel::Zelle;
        // Patrón típico: "Zelle payment from [NOMBRE] [CODIGO_REF]" o "Zelle Payment From [NOMBRE] [REF]"
        let zelle_prefix = if let Some(idx) = norm_desc.find("PAYMENT FROM ") {
            &norm_desc[idx + 13..]
        } else if let Some(idx) = norm_desc.find("FROM ") {
            &norm_desc[idx + 5..]
        } else {
            &norm_desc
        };

        let tokens: Vec<&str> = zelle_prefix.split_whitespace().collect();
        if !tokens.is_empty() {
            // El último token suele ser el código alfanumérico de referencia (ej. BACr49co9j00)
            if tokens.len() > 1 && tokens.last().unwrap().len() >= 6 {
                reference_code = Some(tokens.last().unwrap().to_string());
                let name_tokens = &tokens[..tokens.len() - 1];
                extracted_payer = Some(name_tokens.join(" "));
            } else {
                extracted_payer = Some(tokens.join(" "));
            }
        }
    } else if norm_desc.contains("CASH APP") {
        channel = BankChannel::CashApp;
        // Identificador Cash App / Cristian Fernandez
        if let Some(idx) = norm_desc.find("IND ID:") {
            let rest = &norm_desc[idx + 7..];
            let id_token = rest.split_whitespace().next().unwrap_or("");
            reference_code = Some(id_token.to_string());
        }
    } else if norm_desc.contains("ATM CASH DEPOSIT") || norm_desc.contains("ATM DEPOSIT") {
        channel = BankChannel::AtmDeposit;
    } else if norm_desc.contains("PAYMENTECH") {
        channel = BankChannel::CardPaymentech;
    } else if norm_desc.contains("ACH_COLLECTION")
        || norm_desc.contains("ONLINE ACH DEBIT")
        || is_debit_return
    {
        channel = BankChannel::AchCollection;

        // Extraer código de referencia numérico de la transacción ACH (ej. "Online ACH Debit 9033400917 From...")
        if let Some(idx) = norm_desc.find("ONLINE ACH DEBIT") {
            let rest = &norm_desc[idx + 16..];
            let token = rest.split_whitespace().next().unwrap_or("");
            if !token.is_empty() && token.chars().all(|c| c.is_ascii_digit()) {
                reference_code = Some(token.to_string());
            }
        }

        // Extraer nombre del titular/cliente (ej. "From WilliamFlores (_########5293)")
        if let Some(idx) = norm_desc.find("FROM ") {
            // Extraer desde la descripción original para preservar mayúsculas y minúsculas (CamelCase)
            let raw_rest = if description.len() >= idx + 5 {
                &description[idx + 5..]
            } else {
                &norm_desc[idx + 5..]
            };
            let name_part = raw_rest.split('(').next().unwrap_or(raw_rest).trim();
            if !name_part.is_empty() {
                extracted_payer = Some(clean_payer_name(name_part));
            }
        }
    } else if norm_desc.contains("REAL TIME PAYMENT") || norm_desc.contains("WIRE") {
        channel = BankChannel::WireTransfer;
        if let Some(idx) = norm_desc.find("FROM: ") {
            let rest = &norm_desc[idx + 6..];
            if let Some(end_idx) = rest.find(" REF:") {
                extracted_payer = Some(rest[..end_idx].trim().to_string());
            }
        }
    }

    let final_amount = if is_debit_return {
        -abs_amount
    } else {
        abs_amount
    };

    Some(BankTransaction {
        id: None,
        posting_date: posting_date.trim().to_string(),
        raw_description: description.trim().to_string(),
        amount: final_amount,
        channel,
        extracted_payer_name: extracted_payer,
        reference_code,
        matched_deal_id: None,
        matched_buyer_name: None,
        match_score: 0,
        status,
        suggested_split: None,
        matched_notice_id: None,
        notice_note: None,
    })
}

/// Parsea el contenido completo en formato CSV de un extracto de Chase
pub fn parse_chase_csv_content(csv_content: &str) -> Result<Vec<BankTransaction>, String> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(true)
        .flexible(true)
        .from_reader(csv_content.as_bytes());

    let headers = match reader.headers() {
        Ok(h) => h.clone(),
        Err(e) => return Err(format!("Error al leer cabeceras del CSV: {}", e)),
    };

    let mut date_col_idx = None;
    let mut desc_col_idx = None;
    let mut amount_col_idx = None;
    let mut details_col_idx = None;
    let mut type_col_idx = None;

    for (i, h) in headers.iter().enumerate() {
        let norm_h = normalize_string(h);
        if norm_h == "POSTING DATE" || norm_h == "DATE" || norm_h.contains("POSTING") {
            date_col_idx = Some(i);
        } else if norm_h == "DESCRIPTION" || norm_h == "MEMO" || norm_h.contains("DESCRIP") {
            desc_col_idx = Some(i);
        } else if norm_h == "AMOUNT" || norm_h == "CREDIT" || norm_h.contains("AMOUNT") {
            amount_col_idx = Some(i);
        } else if norm_h == "DETAILS" {
            details_col_idx = Some(i);
        } else if norm_h == "TYPE" {
            type_col_idx = Some(i);
        }
    }

    let date_idx = date_col_idx.unwrap_or(1);
    let desc_idx = desc_col_idx.unwrap_or(2);
    let amt_idx = amount_col_idx.unwrap_or(3);

    let mut transactions = Vec::new();
    for result in reader.records() {
        if let Ok(record) = result {
            let desc = record.get(desc_idx).unwrap_or("");
            let is_debit_return = desc.to_uppercase().contains("DEBIT RETURN");

            // Si es un débito ordinario (gastos, retiros, etc.), se descarta; pero si es un Debit Return, se procesa
            if !is_debit_return {
                if let Some(d_idx) = details_col_idx {
                    if let Some(val) = record.get(d_idx) {
                        if normalize_string(val).contains("DEBIT") {
                            continue;
                        }
                    }
                }

                if let Some(t_idx) = type_col_idx {
                    if let Some(val) = record.get(t_idx) {
                        if normalize_string(val).contains("DEBIT") {
                            continue;
                        }
                    }
                }

                let amt_str = record.get(amt_idx).unwrap_or("");
                if amt_str.contains('-') {
                    continue;
                }
            }

            let amt_str = record.get(amt_idx).unwrap_or("");
            let date = record.get(date_idx).unwrap_or("");

            if let Some(tx) = parse_chase_line(date, desc, amt_str) {
                transactions.push(tx);
            }
        }
    }

    Ok(transactions)
}

/// Parsea un archivo PDF de extracto mensual de Chase extrayendo todos los depósitos
pub fn parse_chase_pdf(bytes: &[u8]) -> Result<Vec<BankTransaction>, String> {
    let text = super::pdf_utils::extract_text_safely(bytes)
        .map_err(|e| format!("Error procesando extracto de Chase: {}", e))?;

    let lines: Vec<&str> = text.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    if lines.is_empty() {
        return Err("El archivo PDF de Chase está vacío o no contiene texto legible.".to_string());
    }

    // 1. Detectar año del resumen a partir del período oficial (ej: "January 01, 2026 through January 30, 2026")
    let re_period_year = regex::Regex::new(r"(?i)(?:through|to)\s+[a-z]+\s+\d{1,2},\s*(20\d{2})").unwrap();
    let re_month_year = regex::Regex::new(r"(?i)(?:January|February|March|April|May|June|July|August|September|October|November|December)\s+\d{1,2},\s*(20\d{2})").unwrap();
    let re_fallback_year = regex::Regex::new(r"\b(202[0-9]|203[0-5])\b").unwrap();

    let mut statement_year = chrono::Local::now().format("%Y").to_string();
    let mut year_found = false;

    for l in lines.iter().take(35) {
        if let Some(caps) = re_period_year.captures(l) {
            statement_year = caps.get(1).unwrap().as_str().to_string();
            year_found = true;
            break;
        } else if let Some(caps) = re_month_year.captures(l) {
            statement_year = caps.get(1).unwrap().as_str().to_string();
            year_found = true;
            break;
        }
    }

    if !year_found {
        for l in lines.iter().take(35) {
            // Evitar líneas postales de Chase como "P O Box 182051" o zip code "Columbus, OH 43218 - 2051"
            let upper = l.to_uppercase();
            if upper.contains("BOX") || upper.contains("COLUMBUS") || upper.contains("P O") {
                continue;
            }
            if let Some(caps) = re_fallback_year.captures(l) {
                statement_year = caps.get(1).unwrap().as_str().to_string();
                break;
            }
        }
    }

    // 2. Identificar el rango de líneas de DEPOSITS AND ADDITIONS
    let re_entry_start = regex::Regex::new(r"^(\d{2}/\d{2})(?:\s+(.*))?$").unwrap();
    let mut in_deposits = false;
    let mut deposit_lines: Vec<&str> = Vec::new();

    let mut line_idx = 0;
    while line_idx < lines.len() {
        let line = lines[line_idx];
        let norm_compact = normalize_string(line).replace(' ', "");

        // Inicio de sección al detectar el encabezado oficial de columnas
        if !in_deposits {
            if norm_compact.contains("DATEDESCRIPTIONAMOUNT") {
                in_deposits = true;
            } else if norm_compact == "DATE" && line_idx + 2 < lines.len() {
                let l1 = normalize_string(lines[line_idx + 1]).replace(' ', "");
                let l2 = normalize_string(lines[line_idx + 2]).replace(' ', "");
                if l1 == "DESCRIPTION" && l2 == "AMOUNT" {
                    in_deposits = true;
                    line_idx += 3;
                    continue;
                }
            }
            line_idx += 1;
            continue;
        }

        if in_deposits {
            // Fin de sección de depósitos al llegar a egresos o balance diario
            if norm_compact.contains("CHECKSPAID")
                || norm_compact.contains("ATM&DEBITCARDWITHDRAWALS")
                || norm_compact.contains("ELECTRONICWITHDRAWALS")
                || norm_compact.contains("OTHERWITHDRAWALS")
                || norm_compact.contains("DAILYENDINGBALANCE")
            {
                let has_real_txs = deposit_lines.iter().any(|l| re_entry_start.is_match(l));
                if has_real_txs && deposit_lines.len() >= 5 {
                    break;
                } else if !has_real_txs {
                    // Si era una tabla inicial sin transacciones con fecha MM/DD, resetear y seguir buscando
                    deposit_lines.clear();
                    in_deposits = false;
                    line_idx += 1;
                    continue;
                }
            }

            // Ignorar encabezados y números de página que se repiten entre hojas
            if norm_compact.contains("CHECKINGSUMMARY")
                || norm_compact.contains("PAGEOF")
                || norm_compact.contains("ACCOUNTNUMBER")
                || norm_compact.contains("DATEDESCRIPTIONAMOUNT")
                || norm_compact.contains("(CONTINUED)")
                || norm_compact.contains("DEPOSITSANDADDITIONS")
                || norm_compact.contains("TOTALDEPOSITSANDADDITIONS")
                || norm_compact.contains("*START*")
                || (norm_compact.contains("*END*") && norm_compact.contains("DEPOSIT"))
            {
                line_idx += 1;
                continue;
            }

            deposit_lines.push(line);
        }
        line_idx += 1;
    }

    if deposit_lines.is_empty() {
        return Err("No se encontró la sección de depósitos ('Deposits and Additions') en el extracto de Chase.".to_string());
    }

    // 3. Agrupar transacciones (cada una inicia con fecha MM/DD)
    // Regex para monto al final de la transacción (requiere espacio separador y tolera espacios OCR espurios)
    let re_trailing_amount = regex::Regex::new(r"^(.*?)\s+\$?\s*([0-9]{1,3}(?:,[0-9]{3})*\.\s*[0-9]{2}|[0-9]+\.\s*[0-9]{2})\s*$").unwrap();

    let mut raw_entries: Vec<(String, String)> = Vec::new();
    let mut current_date = String::new();
    let mut current_buffer = String::new();

    for line in &deposit_lines {
        if let Some(caps) = re_entry_start.captures(line) {
            if !current_date.is_empty() && !current_buffer.is_empty() {
                raw_entries.push((current_date.clone(), current_buffer.trim().to_string()));
            }
            current_date = caps.get(1).unwrap().as_str().to_string();
            current_buffer = caps.get(2).map(|m| m.as_str()).unwrap_or("").to_string();
        } else if !current_date.is_empty() {
            current_buffer.push(' ');
            current_buffer.push_str(line);
        }
    }
    if !current_date.is_empty() && !current_buffer.is_empty() {
        raw_entries.push((current_date, current_buffer.trim().to_string()));
    }

    // También capturar movimientos de Debit Return que puedan figurar en secciones de retiros o ajustes
    for line in &lines {
        if line.to_uppercase().contains("DEBIT RETURN") && re_entry_start.is_match(line) {
            if !deposit_lines.contains(line) {
                if let Some(caps) = re_entry_start.captures(line) {
                    let d = caps.get(1).unwrap().as_str().to_string();
                    let b = caps.get(2).map(|m| m.as_str()).unwrap_or("").to_string();
                    raw_entries.push((d, b));
                }
            }
        }
    }

    // 4. Parsear cada entrada en BankTransaction
    let mut transactions = Vec::new();
    for (date_mm_dd, combined_text) in raw_entries {
        if let Some(caps) = re_trailing_amount.captures(&combined_text) {
            let desc_part = caps.get(1).unwrap().as_str().trim();
            let amt_raw = caps.get(2).unwrap().as_str();
            let amt_clean = amt_raw.replace(' ', "").replace(',', "");

            let full_date = format!("{}/{}", date_mm_dd, statement_year);
            if let Some(tx) = parse_chase_line(&full_date, desc_part, &amt_clean) {
                transactions.push(tx);
            }
        }
    }

    if transactions.is_empty() {
        return Err("No se pudieron extraer transacciones válidas del PDF de Chase.".to_string());
    }

    Ok(transactions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_zelle_line() {
        let line_desc = "Zelle payment from ABDEL GARCIA PAEZ BACr49co9j00";
        let tx = parse_chase_line("09/23/2026", line_desc, "625.00").unwrap();
        assert_eq!(tx.amount, 625.00);
        assert_eq!(tx.channel, BankChannel::Zelle);
        assert_eq!(tx.extracted_payer_name, Some("ABDEL GARCIA PAEZ".to_string()));
        assert_eq!(tx.reference_code, Some("BACR49CO9J00".to_string()));
    }

    #[test]
    fn test_parse_atm_line() {
        let line_desc = "ATM CASH DEPOSIT 09/23 2701 S Unviversity Dr Davie FL";
        let tx = parse_chase_line("09/23/2026", line_desc, "240.00").unwrap();
        assert_eq!(tx.amount, 240.00);
        assert_eq!(tx.channel, BankChannel::AtmDeposit);
        assert_eq!(tx.extracted_payer_name, None);
    }

    #[test]
    fn test_parse_chase_csv_records() {
        let csv_data = r#"Details,Posting Date,Description,Amount,Type,Balance,Check or Slip #
CREDIT,09/23/2026,"Zelle payment from Kevin Henry COFHBHDDI6NP",187.50,PARTNERFI_TO_CHASE, ,,
CREDIT,09/23/2026,"ATM CASH DEPOSIT 09/23 2701 S Unviversity Dr Davie FL",200.00,ATM, ,,
DEBIT,09/23/2026,"Copart Auction Payment",-1500.00,ACH_DEBIT, ,,
CREDIT,10/02/2026,"Online ACH Debit 9033400917 From WilliamFlores (_########5293)",542.00,ACH_COLLECTION, ,,
DEBIT,10/06/2026,"Debit Return: Online ACH Debit 9033400917 From WilliamFlores (_########5293)",-542.00,MISC_DEBIT, ,,
"#;
        let res = parse_chase_csv_content(csv_data).unwrap();
        // Debe ignorar Copart pero incluir el crédito ACH y el Debit Return
        assert_eq!(res.len(), 4);
        assert_eq!(res[0].amount, 187.50);

        let ach_credit = res.iter().find(|t| t.amount == 542.0).unwrap();
        assert_eq!(ach_credit.reference_code, Some("9033400917".to_string()));
        assert_eq!(ach_credit.extracted_payer_name, Some("William Flores".to_string()));
        assert_eq!(ach_credit.status, ReconciliationStatus::Unmatched);

        let ach_return = res.iter().find(|t| t.amount == -542.0).unwrap();
        assert_eq!(ach_return.reference_code, Some("9033400917".to_string()));
        assert_eq!(ach_return.extracted_payer_name, Some("William Flores".to_string()));
        assert_eq!(ach_return.status, ReconciliationStatus::Unmatched);
    }

    #[test]
    fn test_parse_chase_pdf_real_sample() {
        let path = r"d:\Programacion\recursos\Recursos BHPH\20260430.pdf";
        if let Ok(bytes) = std::fs::read(path) {
            let res = parse_chase_pdf(&bytes);
            assert!(res.is_ok(), "Fallo parseando Chase PDF: {:?}", res.err());
            let txs = res.unwrap();
            println!("Transacciones extraídas de Chase PDF: {}", txs.len());
            assert!(!txs.is_empty(), "Debería haber extraído transacciones del PDF");
            // Validar que se extrajeron Zelles
            let zelle_txs: Vec<_> = txs.iter().filter(|t| t.channel == BankChannel::Zelle).collect();
            assert!(!zelle_txs.is_empty(), "Debe haber transacciones Zelle");
            println!("Ejemplo Zelle: {:?}", zelle_txs[0]);
        }
    }

    #[test]
    fn test_parse_chase_pdf_encrypted_real_sample() {
        let path = r"d:\Programacion\recursos\Recursos BHPH\13 de octubre de 2026\20260130-statements-1266- (2).pdf";
        if let Ok(bytes) = std::fs::read(path) {
            let res = parse_chase_pdf(&bytes);
            assert!(res.is_ok(), "Fallo parseando Chase PDF protegido: {:?}", res.err());
            let txs = res.unwrap();
            assert_eq!(txs.len(), 72, "Debería haber extraído 72 transacciones del extracto oficial");

            // Validar que el año detectado es 2026 y no 2051
            assert!(txs.iter().all(|t| t.posting_date.ends_with("/2026")), "Todas las transacciones deben ser del año 2026");

            // Validar que los montos no tengan códigos de referencia pegados
            for t in &txs {
                assert!(t.amount < 100_000.0, "El monto {:?} en '{}' es exorbitante y tiene códigos concatenados", t.amount, t.raw_description);
            }

            // Validar casos específicos que antes estaban corrompidos
            let connor = txs.iter().find(|t| t.raw_description.contains("Connor Ethan Roberts")).unwrap();
            assert_eq!(connor.amount, 250.0);
            assert_eq!(connor.posting_date, "01/05/2026");

            let neuris = txs.iter().find(|t| t.raw_description.contains("Neuris  Gonzalez")).unwrap();
            assert_eq!(neuris.amount, 525.0);
            assert_eq!(neuris.posting_date, "01/09/2026");
        }
    }
}
