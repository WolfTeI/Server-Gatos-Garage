use crate::models::{BankTransaction, Deal, PayerAlias, SuggestedSplit, SuggestedSplitItem};
use super::chase_parser::normalize_string;
use super::match_engine::calculate_token_similarity;

/// Motor de detección automática de depósitos combinados (Split Payments).
/// Identifica cuando un pagador tiene 2 o más contratos activos y el depósito
/// bancario coincide exactamente con la suma de las cuotas pactadas o exigibles.
pub fn detect_suggested_split(
    tx: &BankTransaction,
    deals: &[Deal],
    aliases: &[PayerAlias],
) -> Option<SuggestedSplit> {
    if tx.amount <= 0.0 {
        return None;
    }

    let norm_desc = normalize_string(&tx.raw_description);
    let payer_str = tx.extracted_payer_name.as_deref().unwrap_or(&norm_desc);
    let norm_payer = normalize_string(payer_str);

    if norm_payer.is_empty() {
        return None;
    }

    let is_eligible_deal = |d: &Deal| {
        matches!(d.status, crate::models::DealStatus::Active | crate::models::DealStatus::Delinquent | crate::models::DealStatus::InRepo)
    };

    // 1. Identificar Deals asociados por alias registrado o por similitud de nombre
    // SOLO contratos activos o exigibles (excluye ChargedOff, PaidOff, Cancelled)
    let mut candidate_deals: Vec<&Deal> = Vec::new();

    // Chequeo de aliases
    for alias in aliases {
        let norm_alias = normalize_string(&alias.alias_name);
        if !norm_alias.is_empty() && (norm_payer.contains(&norm_alias) || norm_desc.contains(&norm_alias)) {
            if let Some(d) = deals.iter().find(|d| d.deal_id == alias.deal_id) {
                if is_eligible_deal(d) && !candidate_deals.iter().any(|cd| cd.deal_id == d.deal_id) {
                    candidate_deals.push(d);
                }
            }
        }
    }

    // Chequeo de deals por similitud de nombre del comprador
    for deal in deals {
        if !is_eligible_deal(deal) {
            continue;
        }
        let norm_buyer = normalize_string(&deal.buyer_name);
        let sim = calculate_token_similarity(&norm_payer, &norm_buyer);
        if sim >= 75 && !candidate_deals.iter().any(|cd| cd.deal_id == deal.deal_id) {
            candidate_deals.push(deal);
        }
    }

    // Si el cliente no tiene al menos 2 contratos activos elegibles, no aplica Auto-Split
    if candidate_deals.len() < 2 {
        return None;
    }

    let client_name = candidate_deals[0].buyer_name.clone();

    // 2. Evaluar combinación de cuotas pactadas (Contracted Payment)
    // Se requiere que al menos 2 contratos tengan cuota positiva
    let valid_contracted: Vec<&Deal> = candidate_deals
        .iter()
        .filter(|d| d.contracted_payment > 0.01)
        .copied()
        .collect();

    if valid_contracted.len() >= 2 {
        let sum_contracted: f64 = valid_contracted.iter().map(|d| d.contracted_payment).sum();
        if (sum_contracted - tx.amount).abs() < 0.02 {
            let items = valid_contracted
                .iter()
                .map(|d| SuggestedSplitItem {
                    deal_id: d.deal_id.clone(),
                    buyer_name: d.buyer_name.clone(),
                    vehicle_desc: d.vehicle_desc.clone(),
                    amount: d.contracted_payment,
                    note: format!("Cuota pactada {}", d.vehicle_desc),
                })
                .collect();

            return Some(SuggestedSplit {
                client_name,
                total_amount: tx.amount,
                items,
            });
        }
    }

    // 3. Evaluar combinación de montos exigibles actuales (Due Amount)
    // Se requiere que al menos 2 contratos tengan saldo exigible positivo (> 0.01)
    let valid_due: Vec<&Deal> = candidate_deals
        .iter()
        .filter(|d| d.due_amount > 0.01)
        .copied()
        .collect();

    if valid_due.len() >= 2 {
        let sum_due: f64 = valid_due.iter().map(|d| d.due_amount).sum();
        if (sum_due - tx.amount).abs() < 0.02 {
            let items = valid_due
                .iter()
                .map(|d| SuggestedSplitItem {
                    deal_id: d.deal_id.clone(),
                    buyer_name: d.buyer_name.clone(),
                    vehicle_desc: d.vehicle_desc.clone(),
                    amount: d.due_amount,
                    note: format!("Saldo exigible {}", d.vehicle_desc),
                })
                .collect();

            return Some(SuggestedSplit {
                client_name,
                total_amount: tx.amount,
                items,
            });
        }
    }

    // 4. Evaluar pares específicos si el cliente tiene 3 o más contratos
    if candidate_deals.len() > 2 {
        for i in 0..candidate_deals.len() {
            for j in (i + 1)..candidate_deals.len() {
                let d1 = candidate_deals[i];
                let d2 = candidate_deals[j];
                if d1.contracted_payment > 0.01 && d2.contracted_payment > 0.01 {
                    let pair_sum = d1.contracted_payment + d2.contracted_payment;
                    if (pair_sum - tx.amount).abs() < 0.02 {
                        return Some(SuggestedSplit {
                            client_name: d1.buyer_name.clone(),
                            total_amount: tx.amount,
                            items: vec![
                                SuggestedSplitItem {
                                    deal_id: d1.deal_id.clone(),
                                    buyer_name: d1.buyer_name.clone(),
                                    vehicle_desc: d1.vehicle_desc.clone(),
                                    amount: d1.contracted_payment,
                                    note: format!("Cuota pactada {}", d1.vehicle_desc),
                                },
                                SuggestedSplitItem {
                                    deal_id: d2.deal_id.clone(),
                                    buyer_name: d2.buyer_name.clone(),
                                    vehicle_desc: d2.vehicle_desc.clone(),
                                    amount: d2.contracted_payment,
                                    note: format!("Cuota pactada {}", d2.vehicle_desc),
                                },
                            ],
                        });
                    }
                }
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{BankChannel, DealStatus, ReconciliationStatus};

    #[test]
    fn test_detect_auto_split_two_deals() {
        let deals = vec![
            Deal {
                deal_id: "101".to_string(),
                buyer_name: "CARLOS PROST".to_string(),
                phone: None,
                email: None,
                vehicle_desc: "2018 HYUNDAI TUCSON".to_string(),
                stock_no: None,
                vin: None,
                deal_date: "2025-01-10".to_string(),
                principal_balance: 10000.0,
                interest_balance: 2000.0,
                total_balance: 12000.0,
                contracted_payment: 400.0,
                due_amount: 400.0,
                next_due_date: "2026-10-01".to_string(),
                days_past_due: 0,
                remaining_payments: 30,
                down_payment_balance: 0.0,
                status: DealStatus::Active,
                ..Default::default()
            },
            Deal {
                deal_id: "204".to_string(),
                buyer_name: "CARLOS PROST".to_string(),
                phone: None,
                email: None,
                vehicle_desc: "2019 BMW X1".to_string(),
                stock_no: None,
                vin: None,
                deal_date: "2025-06-15".to_string(),
                principal_balance: 15000.0,
                interest_balance: 4000.0,
                total_balance: 19000.0,
                contracted_payment: 550.0,
                due_amount: 550.0,
                next_due_date: "2026-10-01".to_string(),
                days_past_due: 0,
                remaining_payments: 36,
                down_payment_balance: 0.0,
                status: DealStatus::Active,
                ..Default::default()
            },
        ];

        let tx = BankTransaction {
            id: Some(1),
            posting_date: "2026-09-24".to_string(),
            raw_description: "Zelle payment from CARLOS PROST TRN#992".to_string(),
            amount: 950.0, // 400 + 550
            channel: BankChannel::Zelle,
            extracted_payer_name: Some("CARLOS PROST".to_string()),
            reference_code: None,
            matched_deal_id: None,
            matched_buyer_name: None,
            match_score: 0,
            status: ReconciliationStatus::Unmatched,
            suggested_split: None,
            matched_notice_id: None,
            notice_note: None,
        };

        let split = detect_suggested_split(&tx, &deals, &[]);
        assert!(split.is_some(), "Debería haber detectado el auto-split");

        let s = split.unwrap();
        assert_eq!(s.total_amount, 950.0);
        assert_eq!(s.items.len(), 2);
        assert_eq!(s.items[0].deal_id, "101");
        assert_eq!(s.items[0].amount, 400.0);
        assert_eq!(s.items[1].deal_id, "204");
        assert_eq!(s.items[1].amount, 550.0);
    }

    #[test]
    fn test_no_split_when_one_deal_is_charged_off() {
        let deals = vec![
            Deal {
                deal_id: "325".to_string(),
                buyer_name: "ROLANDO DAIRON MEDERO CUEVAS".to_string(),
                vehicle_desc: "2016 BMW X3".to_string(),
                contracted_payment: 572.0,
                due_amount: 0.0,
                status: DealStatus::ChargedOff,
                ..Default::default()
            },
            Deal {
                deal_id: "290".to_string(),
                buyer_name: "ROLANDO DAIRON MEDERO CUEVAS".to_string(),
                vehicle_desc: "2018 BMW X5".to_string(),
                contracted_payment: 700.0,
                due_amount: 700.0,
                status: DealStatus::Active,
                ..Default::default()
            },
        ];

        let tx = BankTransaction {
            id: Some(1),
            posting_date: "2026-10-14".to_string(),
            raw_description: "Zelle payment from ROLANDO MEDERO TRN#123".to_string(),
            amount: 700.0,
            channel: BankChannel::Zelle,
            extracted_payer_name: Some("ROLANDO MEDERO".to_string()),
            reference_code: None,
            matched_deal_id: None,
            matched_buyer_name: None,
            match_score: 0,
            status: ReconciliationStatus::Unmatched,
            suggested_split: None,
            matched_notice_id: None,
            notice_note: None,
        };

        let split = detect_suggested_split(&tx, &deals, &[]);
        assert!(split.is_none(), "No debe generar auto-split si solo hay 1 contrato activo");
    }
}
