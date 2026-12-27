use chrono::Datelike;
use regex::Regex;
use crate::models::{Deal, DealStatus};

/// Extrae texto y parsea cuentas directamente desde el archivo binario PDF de DealerCenter,
/// detectando de forma automática si corresponde al informe completo 'Report for App BHPH' (18 columnas)
/// o al informe clásico de mora 'Active Accounts'.
pub fn parse_dealer_center_pdf(bytes: &[u8]) -> Result<Vec<Deal>, String> {
    let text = super::pdf_utils::extract_text_safely(bytes)
        .map_err(|e| format!("Error procesando PDF de DealerCenter: {}", e))?;

    // Detección automática inteligente del tipo de informe:
    // Si contiene "Report for App BHPH" o "Signer First Name", se procesa con el nuevo parser completo.
    let deals = if text.contains("Report for App BHPH") || text.contains("Signer First Name") {
        parse_report_for_app_text(&text)
    } else {
        parse_dealer_center_text(&text)
    };

    if deals.is_empty() {
        return Err("No se encontraron cuentas activas válidas en el PDF de DealerCenter.".to_string());
    }
    Ok(deals)
}

/// Parsea explícitamente el nuevo reporte oficial 'Report for App BHPH'
pub fn parse_report_for_app_pdf(bytes: &[u8]) -> Result<Vec<Deal>, String> {
    let text = super::pdf_utils::extract_text_safely(bytes)
        .map_err(|e| format!("Error procesando PDF de Report for App BHPH: {}", e))?;

    let deals = parse_report_for_app_text(&text);
    if deals.is_empty() {
        return Err("No se pudieron extraer cuentas del informe Report for App BHPH.".to_string());
    }
    Ok(deals)
}

/// Parsea el texto del informe oficial de 18 columnas 'Report for App BHPH'
pub fn parse_report_for_app_text(text: &str) -> Vec<Deal> {
    let mut deals = Vec::new();

    // Extraer Run Date del encabezado del informe: ej. "Run Date: 10/13/2026 11:14"
    let re_run_date = Regex::new(r"Run Date:\s*([0-9\s]+/[0-9\s]+/\s*(?:\d\s*){2,4})").unwrap();
    let file_run_date: Option<chrono::NaiveDate> = re_run_date.captures(text)
        .and_then(|c| c.get(1))
        .and_then(|m| {
            let iso = format_date_iso(&clean_digits(m.as_str()));
            chrono::NaiveDate::parse_from_str(&iso, "%Y-%m-%d").ok()
        });
    let ref_date = file_run_date.unwrap_or_else(|| chrono::Utc::now().date_naive());

    let lines: Vec<&str> = text.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    
    let re_line_start = Regex::new(r"^(\d{2,5})\s+(\d{2}/\d{2}/\d{4})\s+(ACTIVE|CHARGE\s+OFF|CANCELLED|PAID\s+OFF|DELINQUENT)\s+(.*)$").unwrap();
    let re_dollar = Regex::new(r"\$([0-9,]+\.[0-9]{2})").unwrap();
    let re_frequency = Regex::new(r"\b(MONTHLY|BI-WEEKLY|BIWEEKLY|WEEKLY|SEMIMONTHLY)\b").unwrap();
    let re_email = Regex::new(r"([A-Za-z0-9\._%+\-]+@[A-Za-z0-9\.\s\-]+\.[A-Za-z]{2,4})").unwrap();
    let re_phone = Regex::new(r"\b(\d{10})\b").unwrap();
    let re_year = Regex::new(r"\b(19\d{2}|20\d{2})\b").unwrap();

    for line in lines {
        if let Some(caps) = re_line_start.captures(line) {
            let deal_id = caps.get(1).unwrap().as_str().to_string();
            let raw_date = caps.get(2).unwrap().as_str();
            let deal_date = format_date_iso(raw_date);
            let status_raw = caps.get(3).unwrap().as_str().to_uppercase();
            let rest = caps.get(4).unwrap().as_str();

            let pre_dollar = rest.split('$').next().unwrap_or("").trim();
            let post_first_dollar = if let Some(idx) = rest.find('$') { &rest[idx..] } else { "" };

            // 1. Montos en dólares
            let dollar_matches: Vec<f64> = re_dollar.captures_iter(post_first_dollar)
                .filter_map(|c| c.get(1).unwrap().as_str().replace(',', "").parse::<f64>().ok())
                .collect();

            let contracted_payment = dollar_matches.get(0).copied().unwrap_or(0.0);
            let financed_amount = dollar_matches.get(1).copied().unwrap_or(0.0);
            let total_balance = dollar_matches.get(2).copied().unwrap_or(0.0);

            // 2. Frecuencia de pago explícita
            let payment_frequency = re_frequency.captures(post_first_dollar)
                .map(|c| c.get(1).unwrap().as_str().replace('-', "").to_uppercase())
                .unwrap_or_else(|| "MONTHLY".to_string());

            // 3. Term / Plazo en cuotas
            let re_term = Regex::new(r"\$[0-9,]+\.[0-9]{2}\s+(\d{1,3})\s+(?:MONTHLY|BI-WEEKLY|BIWEEKLY|WEEKLY)").unwrap();
            let term: i32 = re_term.captures(post_first_dollar)
                .and_then(|c| c.get(1).unwrap().as_str().parse().ok())
                .unwrap_or(0);

            // 4. Contacto: Email y Teléfonos
            let email = re_email.captures(post_first_dollar).map(|c| c.get(1).unwrap().as_str().replace(' ', "").to_lowercase());
            let phones: Vec<String> = re_phone.find_iter(post_first_dollar).map(|m| m.as_str().to_string()).collect();
            let phone = phones.first().cloned();

            // 5. Nombre del comprador, Stock, Año, Vehículo y VIN
            let mut buyer_name = String::new();
            let mut stock_no = String::new();
            let mut vehicle_desc = String::new();
            let mut vin = None;

            if let Some(year_match) = re_year.find(pre_dollar) {
                let year_str = year_match.as_str();
                let before_year = pre_dollar[..year_match.start()].trim();
                let after_year = pre_dollar[year_match.end()..].trim();

                let tokens_before: Vec<&str> = before_year.split_whitespace().collect();
                if let Some(last_tok) = tokens_before.last() {
                    stock_no = last_tok.to_string();
                    buyer_name = tokens_before[..tokens_before.len() - 1].join(" ");
                } else {
                    buyer_name = before_year.to_string();
                }

                // Extracción de VIN de 17 caracteres
                let cleaned_after = after_year.replace(' ', "");
                if cleaned_after.len() >= 17 {
                    let candidate_vin = &cleaned_after[cleaned_after.len() - 17..];
                    if candidate_vin.chars().all(|c| c.is_ascii_alphanumeric()) {
                        vin = Some(candidate_vin.to_string());
                    }
                }

                // Make & Model
                let mut make_model_tokens = Vec::new();
                for tok in after_year.split_whitespace() {
                    let tok_clean = tok.replace(' ', "");
                    if let Some(ref v) = vin {
                        if (v.starts_with(&tok_clean) || v.contains(&tok_clean)) && tok_clean.len() >= 6 {
                            break;
                        }
                    }
                    make_model_tokens.push(tok);
                }
                let make_model = make_model_tokens.join(" ");
                vehicle_desc = format!("{} {}", year_str, make_model).trim().to_string();
            }

            let is_charged_off = status_raw.contains("CHARGE");
            let is_cancelled = status_raw.contains("CANCEL");
            let is_paid_off = status_raw.contains("PAID");

            let (due_amount, next_due_date, days_past_due, remaining_payments, status) = if is_charged_off {
                (0.0, deal_date.clone(), 0, 0, DealStatus::ChargedOff)
            } else if is_cancelled {
                (0.0, deal_date.clone(), 0, 0, DealStatus::Cancelled)
            } else if is_paid_off {
                (0.0, deal_date.clone(), 0, 0, DealStatus::PaidOff)
            } else {
                // Cuenta ACTIVA
                let rem_calc = if contracted_payment > 0.0 {
                    ((total_balance / contracted_payment).round() as i32).clamp(0, term.max(1))
                } else {
                    term
                };

                let deal_dt = chrono::NaiveDate::parse_from_str(&deal_date, "%Y-%m-%d").unwrap_or(ref_date);
                let orig_day = deal_dt.day();
                let cur_year = ref_date.year();
                let cur_month = ref_date.month();

                let (nd, dpd, st) = if payment_frequency == "WEEKLY" {
                    let mut cur = deal_dt + chrono::Duration::days(7);
                    while cur < ref_date {
                        cur += chrono::Duration::days(7);
                    }
                    (cur.format("%Y-%m-%d").to_string(), 0, DealStatus::Active)
                } else if payment_frequency == "BIWEEKLY" || payment_frequency == "BI-WEEKLY" {
                    let mut cur = deal_dt + chrono::Duration::days(14);
                    while cur < ref_date {
                        cur += chrono::Duration::days(14);
                    }
                    (cur.format("%Y-%m-%d").to_string(), 0, DealStatus::Active)
                } else {
                    // Mensual o Semi-mensual
                    let safe_day = orig_day.min(crate::domain::payment_waterfall::days_in_month(cur_year, cur_month));
                    let this_month_due = chrono::NaiveDate::from_ymd_opt(cur_year, cur_month, safe_day).unwrap_or(ref_date);

                    if deal_dt >= ref_date - chrono::Duration::days(28) && this_month_due <= ref_date {
                        let (next_y, next_m) = if cur_month == 12 { (cur_year + 1, 1) } else { (cur_year, cur_month + 1) };
                        let next_safe = orig_day.min(crate::domain::payment_waterfall::days_in_month(next_y, next_m));
                        let next_d = chrono::NaiveDate::from_ymd_opt(next_y, next_m, next_safe).unwrap_or(ref_date);
                        (next_d.format("%Y-%m-%d").to_string(), 0, DealStatus::Active)
                    } else if this_month_due >= ref_date {
                        (this_month_due.format("%Y-%m-%d").to_string(), 0, DealStatus::Active)
                    } else {
                        let diff = (ref_date - this_month_due).num_days() as i32;
                        (
                            this_month_due.format("%Y-%m-%d").to_string(),
                            diff,
                            if diff > 0 { DealStatus::Delinquent } else { DealStatus::Active },
                        )
                    }
                };

                (contracted_payment, nd, dpd, rem_calc, st)
            };

            deals.push(Deal {
                deal_id,
                buyer_name,
                phone,
                email,
                vehicle_desc,
                stock_no: if stock_no.is_empty() { None } else { Some(stock_no) },
                vin,
                deal_date: deal_date.clone(),
                principal_balance: financed_amount,
                interest_balance: (total_balance - financed_amount).max(0.0),
                total_balance,
                contracted_payment,
                due_amount,
                next_due_date,
                days_past_due,
                remaining_payments,
                down_payment_balance: 0.0,
                status,
                insurance_company: None,
                insurance_policy_no: None,
                insurance_due_date: None,
                insurance_status: Some("Active".to_string()),
                payment_frequency: Some(payment_frequency),
                whatsapp_group_url: None,
            });
        }
    }

    deals
}

/// Limpia espacios y caracteres en blanco de cadenas de dígitos o códigos
fn clean_digits(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Normaliza texto colapsando espacios artificiales entre dígitos (ej: "2 0 1 5" -> "2015", "3 0 0" -> "300", "F1 5 0" -> "F150")
fn normalize_digits_spacing(s: &str) -> String {
    let re_digits = Regex::new(r"(\d)\s+(\d)").unwrap();
    let mut text = s.trim().to_string();
    while re_digits.is_match(&text) {
        text = re_digits.replace_all(&text, "$1$2").to_string();
    }
    let re_spaces = Regex::new(r"\s+").unwrap();
    re_spaces.replace_all(&text, " ").trim().to_string()
}

/// Parsea el texto del informe Active Accounts de DealerCenter
pub fn parse_dealer_center_text(text: &str) -> Vec<Deal> {
    let mut deals = Vec::new();

    // Extraer Run Date del encabezado del informe: ej. "Run Date: 10/07/2026 13:30" o "Run Date: 0 9 / 2 4 / 2 0 2 6  1 1 : 1 9"
    // Formato en inglés: MM/DD/YYYY con hora opcional
    // Regexes adaptadas a extracciones de texto con posibles espacios entre dígitos
    let re_run_date = Regex::new(r"Run Date:\s*([0-9\s]+/[0-9\s]+/\s*(?:\d\s*){2,4})").unwrap();
    let file_run_date: Option<chrono::NaiveDate> = re_run_date.captures(text)
        .and_then(|c| c.get(1))
        .and_then(|m| {
            let iso = format_date_iso(&clean_digits(m.as_str()));
            chrono::NaiveDate::parse_from_str(&iso, "%Y-%m-%d").ok()
        });

    let ref_date = file_run_date.unwrap_or_else(|| chrono::Utc::now().date_naive());

    let re_acct = Regex::new(r"Acct No\.\s*([0-9\s]+?)(?:Insurance|Buyer|Principal|\n)").unwrap();
    let re_buyer = Regex::new(r"Buyer\s+([A-Za-z0-9\s,\.\-'\/\&]+?)\s+(?:Auto-Pay|Collector|Fees|Interest|Insurance)").unwrap();
    let re_vehicle = Regex::new(r"Vehicle\s+([A-Za-z0-9\s\.\-]+?)\s+(?:Collector|Fees|Contracted|Stock|Remaining)").unwrap();
    let re_stock = Regex::new(r"Stock No\.\s*([A-Za-z0-9\s\-]+?)(?:Account|Total|Due|\n)").unwrap();
    let re_vin = Regex::new(r"(?:VIN\s*[:#]?\s*([A-HJ-NPR-Z0-9\s]{17,25})|\b([A-HJ-NPR-Z0-9]{17})\b)").unwrap();
    let re_deal_date = Regex::new(r"(?:Deal Date\s*)?([0-9\s]+/[0-9\s]+/[0-9\s]{2,8})").unwrap();
    let re_total_bal = Regex::new(r"Total Balance\s*\$?([0-9\s,\.]+)").unwrap();
    let re_princ_bal = Regex::new(r"Principal\s*\$?([0-9\s,\.]+)").unwrap();
    let re_int_bal = Regex::new(r"Interest\s*\$?([0-9\s,\.]+)").unwrap();
    let re_down_bal = Regex::new(r"Down\s*\$?([0-9\s,\.]+)").unwrap();
    let re_contracted = Regex::new(r"Contracted Payment\s*\$?([0-9\s,\.]+)").unwrap();
    let re_due_amt = Regex::new(r"Due Amount\s*\$?([0-9\s,\.]+)").unwrap();
    let re_due_date = Regex::new(r"Due Date\s*([0-9\s]+/[0-9\s]+/[0-9\s]{2,8})").unwrap();
    let re_days_pd = Regex::new(r"Days Past Due\s*([0-9\s]+?)(?:\s*[A-Za-z]|\n|$)").unwrap();
    let re_rem_pmts = Regex::new(r"Remaining Payments\s*([0-9\s]+?)(?:\s*[A-Za-z]|\n|$)").unwrap();
    let re_spaces = Regex::new(r"\s+").unwrap();

    // Dividir por bloques de cuenta
    let blocks: Vec<&str> = text.split("Deal Date").collect();

    for block in blocks {
        if !block.contains("Acct No.") {
            continue;
        }

        let deal_id = match re_acct.captures(block) {
            Some(c) => clean_digits(c.get(1).map_or("", |m| m.as_str())),
            None => continue,
        };

        if deal_id.is_empty() {
            continue;
        }

        let buyer_name = re_buyer.captures(block)
            .and_then(|c| c.get(1))
            .map(|m| re_spaces.replace_all(m.as_str().trim(), " ").trim().to_string())
            .unwrap_or_else(|| format!("CLIENTE #{}", deal_id));

        let vehicle_desc = re_vehicle.captures(block)
            .and_then(|c| c.get(1))
            .map(|m| normalize_digits_spacing(m.as_str()))
            .unwrap_or_else(|| "VEHÍCULO BHPH".to_string());

        let stock_no = re_stock.captures(block)
            .and_then(|c| c.get(1))
            .map(|m| clean_digits(m.as_str()));

        let vin = re_vin.captures(block)
            .and_then(|c| c.get(1).or_else(|| c.get(2)))
            .map(|m| clean_digits(m.as_str()))
            .filter(|s| s.len() == 17);

        let deal_date = re_deal_date.captures(block)
            .and_then(|c| c.get(1))
            .map(|m| format_date_iso(&clean_digits(m.as_str())))
            .unwrap_or_else(|| "2026-09-01".to_string());

        let total_balance = re_total_bal.captures(block)
            .and_then(|c| c.get(1))
            .map(|m| parse_amount(m.as_str()))
            .unwrap_or(0.0);

        let principal_balance = re_princ_bal.captures(block)
            .and_then(|c| c.get(1))
            .map(|m| parse_amount(m.as_str()))
            .unwrap_or(0.0);

        let interest_balance = re_int_bal.captures(block)
            .and_then(|c| c.get(1))
            .map(|m| parse_amount(m.as_str()))
            .unwrap_or(0.0);

        let down_payment_balance = re_down_bal.captures(block)
            .and_then(|c| c.get(1))
            .map(|m| parse_amount(m.as_str()))
            .unwrap_or(0.0);

        let contracted_payment = re_contracted.captures(block)
            .and_then(|c| c.get(1))
            .map(|m| parse_amount(m.as_str()))
            .unwrap_or(0.0);

        let due_amount = re_due_amt.captures(block)
            .and_then(|c| c.get(1))
            .map(|m| parse_amount(m.as_str()))
            .unwrap_or(0.0);

        let raw_next_due = re_due_date.captures(block)
            .and_then(|c| c.get(1))
            .map(|m| format_date_iso(&clean_digits(m.as_str())))
            .unwrap_or_else(|| "2026-10-01".to_string());

        let days_past_due = re_days_pd.captures(block)
            .and_then(|c| c.get(1))
            .and_then(|m| clean_digits(m.as_str()).parse::<i32>().ok())
            .unwrap_or(0);

        let remaining_payments = re_rem_pmts.captures(block)
            .and_then(|c| c.get(1))
            .and_then(|m| clean_digits(m.as_str()).parse::<i32>().ok())
            .unwrap_or(48);

        let (effective_dpd, status) = if due_amount <= 0.001 {
            (0, DealStatus::Active)
        } else if days_past_due > 0 {
            (days_past_due, DealStatus::Delinquent)
        } else {
            (0, DealStatus::Active)
        };

        let next_due_date = crate::domain::payment_waterfall::align_due_date_to_current_cycle(
            &deal_date,
            &raw_next_due,
            effective_dpd,
            due_amount,
            ref_date,
        );

        let inferred_cadence = infer_cadence_from_deal_block(block, contracted_payment, &deal_date, &raw_next_due);

        deals.push(Deal {
            deal_id,
            buyer_name,
            phone: None,
            email: None,
            vehicle_desc,
            stock_no,
            vin,
            deal_date,
            principal_balance,
            interest_balance,
            total_balance,
            contracted_payment,
            due_amount,
            next_due_date,
            days_past_due: effective_dpd,
            remaining_payments,
            down_payment_balance,
            status,
            insurance_company: None,
            insurance_policy_no: None,
            insurance_due_date: None,
            insurance_status: Some("Active".to_string()),
            payment_frequency: Some(inferred_cadence),
            whatsapp_group_url: None,
        });
    }

    deals
}

/// Infiere la cadencia de pago (WEEKLY, BIWEEKLY, MONTHLY) analizando pagos históricos, fechas o cuota
fn infer_cadence_from_deal_block(
    block: &str,
    contracted_payment: f64,
    deal_date: &str,
    next_due_date: &str,
) -> String {
    // 1. Analizar pagos históricos impresos en el bloque de DealerCenter
    let re_pmt_date = Regex::new(r"([0-9\s]+/[0-9\s]+/[0-9\s]{2,8})\s*\$[0-9\s,\.]+").unwrap();
    let mut dates = Vec::new();
    for cap in re_pmt_date.captures_iter(block) {
        if let Some(m) = cap.get(1) {
            let iso = format_date_iso(&clean_digits(m.as_str()));
            if let Ok(d) = chrono::NaiveDate::parse_from_str(&iso, "%Y-%m-%d") {
                dates.push(d);
            }
        }
    }
    dates.sort();
    dates.dedup();

    if dates.len() >= 2 {
        let diffs: Vec<i64> = dates.windows(2).map(|w| (w[1] - w[0]).num_days().abs()).filter(|&d| d > 0).collect();
        if !diffs.is_empty() {
            let avg_diff = diffs.iter().sum::<i64>() / diffs.len() as i64;
            if (5..=9).contains(&avg_diff) {
                return "WEEKLY".to_string();
            }
            if (10..=20).contains(&avg_diff) {
                return "BIWEEKLY".to_string();
            }
            if (25..=35).contains(&avg_diff) {
                return "MONTHLY".to_string();
            }
        }
    }

    // 2. Analizar distancia entre fecha de contrato y primer vencimiento
    if let (Ok(d_start), Ok(d_due)) = (
        chrono::NaiveDate::parse_from_str(deal_date, "%Y-%m-%d"),
        chrono::NaiveDate::parse_from_str(next_due_date, "%Y-%m-%d"),
    ) {
        let diff = (d_due - d_start).num_days().abs();
        if (5..=9).contains(&diff) {
            return "WEEKLY".to_string();
        }
        if (10..=20).contains(&diff) {
            return "BIWEEKLY".to_string();
        }
        if (25..=35).contains(&diff) {
            return "MONTHLY".to_string();
        }
    }

    // 3. Inferencia por umbral de cuota pactada estándar en BHPH
    if contracted_payment > 0.0 && contracted_payment <= 250.0 {
        "WEEKLY".to_string()
    } else if contracted_payment >= 640.0 {
        "MONTHLY".to_string()
    } else {
        "BIWEEKLY".to_string()
    }
}

fn parse_amount(s: &str) -> f64 {
    let clean = clean_digits(s).replace('$', "").replace(',', "");
    clean.parse::<f64>().unwrap_or(0.0)
}

fn format_date_iso(mmddyyyy: &str) -> String {
    let clean = clean_digits(mmddyyyy);
    let parts: Vec<&str> = clean.split('/').collect();
    if parts.len() == 3 {
        let year = parts[2];
        let full_year = if year.len() == 2 {
            format!("20{}", year)
        } else {
            year.to_string()
        };
        format!("{}-{:0>2}-{:0>2}", full_year, parts[0], parts[1])
    } else {
        clean
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_sample_dealer_center_text() {
        let sample = "Run Date: 09/24/2026\nDeal Date 09/18/2026 Account Status A C T I V E Down $2,100.00 Side Note $0.00 Due Date 10/02/2026 Acct No. 575 Insurance Status UNKNOWN Principal $18,332.68 Buyer VIRGEN D ZAMORA DEL ROSARIO Auto-Pay Status INACTIVE Interest $13,150.45 Days Past Due 0 Vehicle 2015 MINI HARDTOP 4 DOOR Collector Fees $0.00 Contracted Payment $584.00 Stock No. B57859 Account Owner BHPH Total Balance $33,583.13 Due Amount $525.00 Remaining Payments 54";

        let deals = parse_dealer_center_text(sample);
        assert_eq!(deals.len(), 1);
        let d = &deals[0];
        assert_eq!(d.deal_id, "575");
        assert_eq!(d.buyer_name, "VIRGEN D ZAMORA DEL ROSARIO");
        assert_eq!(d.vehicle_desc, "2015 MINI HARDTOP 4 DOOR");
        assert_eq!(d.stock_no.as_deref(), Some("B57859"));
        assert_eq!(d.deal_date, "2026-09-18");
        assert_eq!(d.total_balance, 33583.13);
        assert_eq!(d.due_amount, 525.0);
        assert_eq!(d.next_due_date, "2026-10-02");
        assert_eq!(d.days_past_due, 0);
        assert_eq!(d.remaining_payments, 54);
    }

    #[test]
    fn test_parse_run_date_from_header() {
        // Formato espaciado de PDF con hora
        let text_spaced = "Run By: Rocio CERVANTES\nRun Date: 0 9 / 2 4 / 2 0 2 6  1 1 : 1 9\nDeal Date 09/18/2026 Acct No. 100 Buyer TEST Due Date 10/02/2026 Total Balance $1000 Due Amount $0 Days Past Due 0";
        let deals_spaced = parse_dealer_center_text(text_spaced);
        assert_eq!(deals_spaced.len(), 1);

        // Formato estándar limpio con hora (imagen reciente del usuario)
        let text_standard = "Run By: Rocio CERVANTES\nRun Date: 10/07/2026 13:30\nDeal Date 10/06/2026 Acct No. 101 Buyer TEST 2 Due Date 10/20/2026 Total Balance $2000 Due Amount $0 Days Past Due 0";
        let deals_standard = parse_dealer_center_text(text_standard);
        assert_eq!(deals_standard.len(), 1);
        assert_eq!(deals_standard[0].next_due_date, "2026-10-20");
    }

    #[test]
    fn test_parse_real_pdf_file_if_present() {
        let path = "d:/Programacion/recursos/Recursos BHPH/Active Accounts (5).pdf";
        if let Ok(bytes) = std::fs::read(path) {
            let res = parse_dealer_center_pdf(&bytes);
            assert!(res.is_ok(), "Fallo al parsear PDF real: {:?}", res.err());
            let deals = res.unwrap();
            assert!(deals.len() >= 70, "Se esperaba extraer al menos 70 cuentas, pero se extrajeron {}", deals.len());
        }
    }

    #[test]
    fn test_parse_october_7_pdf_if_present() {
        let path5 = "d:/Programacion/recursos/Recursos BHPH/Active Accounts (5).pdf";
        let path6 = "d:/Programacion/recursos/Recursos BHPH/07 de octubre de 2026/Active Accounts (6).pdf";
        if let (Ok(b5), Ok(b6)) = (std::fs::read(path5), std::fs::read(path6)) {
            let deals5 = parse_dealer_center_pdf(&b5).unwrap();
            let deals6 = parse_dealer_center_pdf(&b6).unwrap();
            println!(">>> TOTAL DEALS EN CORTE 5 (Septiembre): {}", deals5.len());
            println!(">>> TOTAL DEALS EN CORTE 6 (Octubre):    {}", deals6.len());

            let ids6: std::collections::HashSet<String> = deals6.iter().map(|d| d.deal_id.clone()).collect();
            let ids5: std::collections::HashSet<String> = deals5.iter().map(|d| d.deal_id.clone()).collect();

            let _missing_in_6: Vec<&Deal> = deals5.iter().filter(|d| !ids6.contains(&d.deal_id)).collect();
            let _new_in_6: Vec<&Deal> = deals6.iter().filter(|d| !ids5.contains(&d.deal_id)).collect();
        }
    }
}
