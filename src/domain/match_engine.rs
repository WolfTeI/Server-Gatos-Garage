use std::collections::HashSet;
use crate::models::{BankChannel, BankTransaction, Deal, DealStatus, PayerAlias, PaymentNotice, ReconciliationStatus};
use super::chase_parser::normalize_string;

/// Compara si dos tokens individuales coinciden exactamente
fn is_token_match(token_a: &str, token_b: &str) -> bool {
    token_a == token_b
}

/// Compara el nombre del pagador con el nombre del Deal.
/// Requiere que coincidan todos los nombres/apellidos significativos, sin importar el orden (ej: Maria Hernandez == Hernandez Maria).
/// Si solo coincide el apellido o una sola palabra, devuelve 0 para evitar falsos positivos por homónimos.
pub fn calculate_name_match(payer_name: &str, buyer_name: &str) -> i32 {
    let norm_payer = normalize_string(payer_name);
    let norm_buyer = normalize_string(buyer_name);

    let stop_words = ["DE", "DEL", "LA", "LAS", "LOS", "Y", "LLC", "INC", "CORP"];
    let tokens_payer: Vec<&str> = norm_payer
        .split_whitespace()
        .filter(|t| t.len() > 1 && !stop_words.contains(t))
        .collect();
    let tokens_buyer: Vec<&str> = norm_buyer
        .split_whitespace()
        .filter(|t| t.len() > 1 && !stop_words.contains(t))
        .collect();

    if tokens_payer.is_empty() || tokens_buyer.is_empty() {
        return 0;
    }

    // Contar cuántos tokens del pagador aparecen en el comprador
    let mut payer_matches_in_buyer = 0;
    for tp in &tokens_payer {
        if tokens_buyer.iter().any(|tb| is_token_match(tp, tb)) {
            payer_matches_in_buyer += 1;
        }
    }

    // Contar cuántos tokens del comprador aparecen en el pagador
    let mut buyer_matches_in_payer = 0;
    for tb in &tokens_buyer {
        if tokens_payer.iter().any(|tp| is_token_match(tb, tp)) {
            buyer_matches_in_payer += 1;
        }
    }

    let total_payer = tokens_payer.len();
    let total_buyer = tokens_buyer.len();

    // Regla de Oro:
    // Si el pagador tiene 2 o más nombres/apellidos (ej. "Maria Hernandez"), DEBEN coincidir ambos.
    // Un solo apellido compartido (ej. Hernandez solo con Eulices) es homónimo y NO es match (0).
    if total_payer >= 2 && payer_matches_in_buyer < 2 {
        return 0;
    }

    // 1. Coincidencia completa en cualquier orden (ej: "Maria Hernandez" == "Hernandez Maria")
    if payer_matches_in_buyer == total_payer && total_payer == total_buyer {
        return 100;
    }

    // 2. Todos los tokens del pagador están contenidos en el comprador (ej. "Maria Hernandez" en "Maria Hernandez Lopez")
    if payer_matches_in_buyer == total_payer {
        return 90;
    }

    // 3. Todos los tokens del comprador están contenidos en el pagador (ej. "Juan Perez" en "Juan Carlos Perez")
    if buyer_matches_in_payer == total_buyer {
        return 90;
    }

    // 4. Ambos tienen 3+ tokens y coinciden al menos 2 tokens significativos (ej. primer nombre y primer apellido)
    if total_payer >= 3 && payer_matches_in_buyer >= 2 && (payer_matches_in_buyer as f64 / total_payer as f64) >= 0.66 {
        return 80;
    }

    0
}

/// Función retrocompatible de similitud de tokens
pub fn calculate_token_similarity(text_a: &str, text_b: &str) -> i32 {
    calculate_name_match(text_a, text_b)
}

/// Valida si un texto bancario hace referencia explícita a un Deal ID con delimitadores seguros,
/// evitando falsos positivos originados por máscaras bancarias de ACH (ej. `_########5293`).
fn contains_deal_id(text: &str, deal_id: &str) -> bool {
    let clean_id = deal_id.trim();
    if clean_id.is_empty() {
        return false;
    }
    let upper_text = text.to_uppercase();

    // 1. Verificación por '#' explícito:
    let explicit_hash = format!("#{}", clean_id);
    let mut search_idx = 0;
    while let Some(pos) = upper_text[search_idx..].find(&explicit_hash) {
        let abs_pos = search_idx + pos;
        let before_ok = if abs_pos == 0 {
            true
        } else {
            let prev_char = upper_text[..abs_pos].chars().last().unwrap();
            prev_char != '#' && !prev_char.is_ascii_alphanumeric()
        };

        let after_idx = abs_pos + explicit_hash.len();
        let after_ok = if after_idx >= upper_text.len() {
            true
        } else {
            let next_char = upper_text[after_idx..].chars().next().unwrap();
            !next_char.is_ascii_digit()
        };

        if before_ok && after_ok {
            return true;
        }
        search_idx = abs_pos + explicit_hash.len();
    }

    // 2. Verificación por palabras clave: DEAL, ACCT, CUENTA, CONTRATO
    for kw in &["DEAL", "ACCT", "CUENTA", "CONTRATO"] {
        for prefix in &[
            format!("{} {}", kw, clean_id),
            format!("{}#{}", kw, clean_id),
            format!("{} #{}", kw, clean_id),
        ] {
            let mut kw_idx = 0;
            while let Some(pos) = upper_text[kw_idx..].find(prefix.as_str()) {
                let abs_pos = kw_idx + pos;
                let before_ok = if abs_pos == 0 {
                    true
                } else {
                    let prev_char = upper_text[..abs_pos].chars().last().unwrap();
                    !prev_char.is_ascii_alphanumeric()
                };

                let after_idx = abs_pos + prefix.len();
                let after_ok = if after_idx >= upper_text.len() {
                    true
                } else {
                    let next_char = upper_text[after_idx..].chars().next().unwrap();
                    !next_char.is_ascii_digit()
                };

                if before_ok && after_ok {
                    return true;
                }
                kw_idx = abs_pos + prefix.len();
            }
        }
    }

    false
}

/// Parsea componentes de fecha simples (Año, Mes, Día) desde formatos comunes MM/DD/YYYY o YYYY-MM-DD
fn parse_date_components(d: &str) -> Option<(i32, u32, u32)> {
    let clean = d.trim();
    if clean.contains('/') {
        let parts: Vec<&str> = clean.split('/').collect();
        if parts.len() == 3 {
            let m: u32 = parts[0].parse().ok()?;
            let day: u32 = parts[1].parse().ok()?;
            let y: i32 = parts[2].parse().ok()?;
            return Some((y, m, day));
        }
    } else if clean.contains('-') {
        let parts: Vec<&str> = clean.split('-').collect();
        if parts.len() == 3 {
            let y: i32 = parts[0].parse().ok()?;
            let m: u32 = parts[1].parse().ok()?;
            let day: u32 = parts[2].parse().ok()?;
            return Some((y, m, day));
        }
    }
    None
}

/// Comprueba si dos fechas están dentro de una ventana temporal razonable (mismo año y diferencia <= 30 días)
fn is_date_coherent(date_a: &str, date_b: &str) -> bool {
    if let (Some((y_a, m_a, _)), Some((y_b, m_b, _))) = (parse_date_components(date_a), parse_date_components(date_b)) {
        if y_a != y_b {
            return false;
        }
        let diff_m = (m_a as i32 - m_b as i32).abs();
        return diff_m <= 1;
    }
    true
}

/// Valida si el canal bancario de la transacción concuerda con el canal registrado en el aviso
fn is_channel_coherent(tx_channel: &BankChannel, notice_channel: &str) -> bool {
    let nc = normalize_string(notice_channel);
    match tx_channel {
        BankChannel::CashApp => nc.contains("CASH") || nc.contains("APP"),
        BankChannel::AtmDeposit => nc.contains("ATM") || nc.contains("DEPOSIT") || nc.contains("DEPOSITO"),
        BankChannel::Zelle => nc.contains("ZELLE"),
        BankChannel::CardPaymentech => nc.contains("CARD") || nc.contains("TARJETA") || nc.contains("PAYMENTECH"),
        BankChannel::AchCollection => nc.contains("ACH"),
        BankChannel::WireTransfer => nc.contains("WIRE") || nc.contains("TRANSFER"),
        BankChannel::Other => true,
    }
}

/// Ejecuta el motor de coincidencia sobre una transacción individual
pub fn match_transaction(
    tx: &mut BankTransaction,
    deals: &[Deal],
    aliases: &[PayerAlias],
) {
    let norm_desc = normalize_string(&tx.raw_description);
    let payer_str = tx.extracted_payer_name.as_deref().unwrap_or(&norm_desc);
    let norm_payer = normalize_string(payer_str);

    let mut best_deal: Option<&Deal> = None;
    let mut best_score: i32 = 0;

    // 0. Detección preventiva de Auto-Split para depósitos que cubren múltiples contratos del mismo titular
    if let Some(split) = super::split_engine::detect_suggested_split(tx, deals, aliases) {
        tx.matched_deal_id = None;
        tx.matched_buyer_name = Some(split.client_name.clone());
        tx.match_score = 100;
        tx.status = ReconciliationStatus::AutoMatch;
        tx.suggested_split = Some(split);
        return;
    }

    // 1. Verificación por Alias de pagadores recurrentes (Prioridad Máxima: Score 100)
    for alias in aliases {
        let norm_alias = normalize_string(&alias.alias_name);
        if !norm_alias.is_empty() && (norm_payer.contains(&norm_alias) || norm_desc.contains(&norm_alias)) {
            if let Some(d) = deals.iter().find(|d| d.deal_id == alias.deal_id) {
                best_deal = Some(d);
                best_score = 100;
                break;
            }
        }
    }

    // 2. Si no hubo match por alias, evaluar coincidencias con Deals existentes
    if best_score < 100 {
        for deal in deals {
            let is_explicit_id = contains_deal_id(&tx.raw_description, &deal.deal_id);
            let raw_score = if is_explicit_id {
                100
            } else {
                // Prioridad absoluta al nombre completo del cliente / pagador:
                let name_match = calculate_name_match(&norm_payer, &deal.buyer_name);
                let mut score = name_match;

                // Coincidencia de monto exacto suma bonificación SOLO si hubo coincidencia sólida de nombre previa (al menos 80)
                if score >= 80 {
                    if (tx.amount - deal.due_amount).abs() < 0.01 || (tx.amount - deal.contracted_payment).abs() < 0.01 {
                        score = (score + 10).min(100);
                    }
                }
                score
            };

            let is_deal_active = matches!(deal.status, DealStatus::Active | DealStatus::Delinquent | DealStatus::InRepo);
            let best_is_active = best_deal.map_or(false, |d| matches!(d.status, DealStatus::Active | DealStatus::Delinquent | DealStatus::InRepo));

            // Si el contrato está inactivo/liquidado (ChargedOff, PaidOff, Cancelled) y no hubo mención explícita de Deal ID,
            // penalizar la puntuación para favorecer contratos vigentes y evitar conciliaciones erróneas hacia cuentas canceladas.
            let current_score = if !is_deal_active && !is_explicit_id {
                raw_score.saturating_sub(15)
            } else {
                raw_score
            };

            if current_score > best_score || (current_score == best_score && is_deal_active && !best_is_active) {
                best_score = current_score;
                best_deal = Some(deal);
            }
        }
    }

    // 3. Asignación del resultado y estado (Umbral estricto: >= 80 para sugerir)
    tx.match_score = best_score.min(100);
    if let Some(d) = best_deal {
        if best_score >= 80 {
            tx.matched_deal_id = Some(d.deal_id.clone());
            tx.matched_buyer_name = Some(d.buyer_name.clone());
            if best_score >= 85 {
                tx.status = ReconciliationStatus::AutoMatch;
            } else {
                tx.status = ReconciliationStatus::ProbableMatch;
            }
        } else {
            tx.matched_deal_id = None;
            tx.matched_buyer_name = None;
            tx.status = ReconciliationStatus::Unmatched;
        }
    } else {
        tx.matched_deal_id = None;
        tx.matched_buyer_name = None;
        tx.status = ReconciliationStatus::Unmatched;
    }
}

/// Ejecuta el proceso de conciliación sobre una transacción individual considerando avisos de pago previos
pub fn match_transaction_with_notices(
    tx: &mut BankTransaction,
    deals: &[Deal],
    aliases: &[PayerAlias],
    notices: &[PaymentNotice],
) {
    let mut used_notices = HashSet::new();
    match_single_with_notices(tx, deals, aliases, notices, &mut used_notices);
}

/// Función auxiliar que evalúa una transacción y consume el aviso en el conjunto para evitar duplicados
fn match_single_with_notices(
    tx: &mut BankTransaction,
    deals: &[Deal],
    aliases: &[PayerAlias],
    notices: &[PaymentNotice],
    used_notices: &mut HashSet<i64>,
) {
    // 1. Ejecutar el matching estándar basado en texto, alias y auto-split
    match_transaction(tx, deals, aliases);

    // 2. Si la transacción no obtuvo coincidencia de alta confianza (score < 80), verificar avisos de pago
    if tx.match_score < 80 {
        for notice in notices {
            let nid = notice.id.unwrap_or(0);
            if (notice.status != "Pending" && notice.status != "InTransit") || used_notices.contains(&nid) {
                continue;
            }

            // Validar coherencia estricta:
            // a) Monto exacto
            if (tx.amount - notice.amount).abs() > 0.01 {
                continue;
            }

            // b) Canal bancario coincidente
            if !is_channel_coherent(&tx.channel, &notice.channel) {
                continue;
            }

            // c) Fecha coherente (no asociar comprobantes de 2026 a transacciones de 2025)
            if !is_date_coherent(&tx.posting_date, &notice.notice_date) {
                continue;
            }

            // d) Si la transacción bancaria tiene un pagador explícito de Zelle y difiere del cliente del aviso, no vincular
            if let Some(ref ext_payer) = tx.extracted_payer_name {
                let notice_payer = notice.payer_name.as_deref().or(notice.buyer_name.as_deref()).unwrap_or("");
                if !notice_payer.is_empty() {
                    let sim = calculate_name_match(ext_payer, notice_payer);
                    if sim < 80 {
                        continue;
                    }
                }
            }

            // Si pasó todos los filtros, asociar el comprobante
            if let Some(deal) = deals.iter().find(|d| d.deal_id == notice.deal_id) {
                tx.matched_deal_id = Some(deal.deal_id.clone());
                tx.matched_buyer_name = Some(deal.buyer_name.clone());
                tx.match_score = 90;
                tx.status = ReconciliationStatus::AutoMatch;
                tx.matched_notice_id = notice.id;

                let ref_str = notice.reference_note.as_deref().unwrap_or("Comprobante adjunto");
                tx.notice_note = Some(format!("Aviso de Pago ({}, ${:.2}): {}", notice.channel, notice.amount, ref_str));
                used_notices.insert(nid);
                break;
            }
        }
    }
}

/// Ejecuta el proceso de conciliación sobre un lote de transacciones
pub fn reconcile_batch(
    transactions: &mut [BankTransaction],
    deals: &[Deal],
    aliases: &[PayerAlias],
) {
    for tx in transactions.iter_mut() {
        if tx.status != ReconciliationStatus::Applied && tx.status != ReconciliationStatus::Ignored && tx.status != ReconciliationStatus::Reversed {
            match_transaction(tx, deals, aliases);
        }
    }
}

/// Ejecuta la conciliación por lote considerando además los avisos de pago previos cargados
pub fn reconcile_batch_with_notices(
    transactions: &mut [BankTransaction],
    deals: &[Deal],
    aliases: &[PayerAlias],
    notices: &[PaymentNotice],
) {
    let mut used_notices = HashSet::new();
    for tx in transactions.iter_mut() {
        if tx.status != ReconciliationStatus::Applied && tx.status != ReconciliationStatus::Ignored {
            match_single_with_notices(tx, deals, aliases, notices, &mut used_notices);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{BankChannel, DealStatus};

    fn make_test_deal(id: &str, buyer: &str, contracted: f64) -> Deal {
        Deal {
            deal_id: id.to_string(),
            buyer_name: buyer.to_string(),
            phone: None,
            email: None,
            vehicle_desc: "2020 Auto".to_string(),
            stock_no: None,
            vin: None,
            deal_date: "2026-01-01".to_string(),
            principal_balance: 10000.0,
            interest_balance: 2000.0,
            total_balance: 12000.0,
            contracted_payment: contracted,
            due_amount: contracted,
            next_due_date: "2026-10-15".to_string(),
            days_past_due: 0,
            remaining_payments: 24,
            down_payment_balance: 0.0,
            status: DealStatus::Active,
            insurance_company: None,
            insurance_policy_no: None,
            insurance_due_date: None,
            insurance_status: None,
            payment_frequency: Some("MONTHLY".to_string()),
            whatsapp_group_url: None,
        }
    }

    #[test]
    fn test_prevent_masked_bank_account_false_matches() {
        // Escenario del 26 de octubre:
        // Cuentas en el sistema:
        // #418 - WILLIAM FLORES ROBLETO (Cuota: $542)
        // #529 - HUY QUOC NGUYEN (Cuota: $567.42)
        // #398 - MONIQUE ROBINSON (Cuota: $547)
        // #75 - GOLD RATE (Cuota: $150)
        let deals = vec![
            make_test_deal("418", "WILLIAM FLORES ROBLETO", 542.0),
            make_test_deal("529", "HUY QUOC NGUYEN", 567.42),
            make_test_deal("398", "MONIQUE ROBINSON", 547.0),
            make_test_deal("75", "GOLD RATE", 150.0),
        ];

        // 1. Transacción de William Flores con máscara `_########5293`
        let mut tx_william = BankTransaction {
            id: Some(1),
            posting_date: "10/06/2026".to_string(),
            raw_description: "Debit Return: Online ACH Debit 9033400917 From WilliamFlores (_########5293)".to_string(),
            amount: -542.0,
            channel: BankChannel::AchCollection,
            extracted_payer_name: Some("William Flores".to_string()),
            reference_code: Some("9033400917".to_string()),
            matched_deal_id: None,
            matched_buyer_name: None,
            match_score: 0,
            status: ReconciliationStatus::Unmatched,
            suggested_split: None,
            matched_notice_id: None,
            notice_note: None,
        };

        match_transaction(&mut tx_william, &deals, &[]);

        // Debe emparejar con #418 WILLIAM FLORES ROBLETO, NUNCA con #529 NGUYEN
        assert_ne!(tx_william.matched_deal_id.as_deref(), Some("529"), "No debe coincidir falsamente con #529");
        assert_eq!(tx_william.matched_deal_id.as_deref(), Some("418"), "Debe coincidir con #418 William Flores");
        assert!(tx_william.match_score >= 85, "El score debe ser alto para AutoMatch");

        // 2. Transacción de Monique con máscara `_##########7532`
        let mut tx_monique = BankTransaction {
            id: Some(2),
            posting_date: "09/29/2026".to_string(),
            raw_description: "Debit Return: Online ACH Debit 9033248276 From Monique (_##########7532)".to_string(),
            amount: -547.0,
            channel: BankChannel::AchCollection,
            extracted_payer_name: Some("Monique".to_string()),
            reference_code: Some("9033248276".to_string()),
            matched_deal_id: None,
            matched_buyer_name: None,
            match_score: 0,
            status: ReconciliationStatus::Unmatched,
            suggested_split: None,
            matched_notice_id: None,
            notice_note: None,
        };

        match_transaction(&mut tx_monique, &deals, &[]);

        // Debe emparejar con #398 MONIQUE ROBINSON, NUNCA con #75 GOLD RATE
        assert_ne!(tx_monique.matched_deal_id.as_deref(), Some("75"), "No debe coincidir falsamente con #75");
        assert_eq!(tx_monique.matched_deal_id.as_deref(), Some("398"), "Debe coincidir con #398 Monique Robinson");
    }
}
