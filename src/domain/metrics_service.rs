use super::deal_service::{calculate_reputation, is_date_due_soon};
use crate::models::{
    DashboardMetricsDto, Deal, DealStatus, EnrichedDealDto, NoticeConfig, NoticeLevel,
    ReputationTier,
};
use chrono::{NaiveDate, Utc};

/// Obtiene las métricas consolidadas del Dashboard a partir de Deals enriquecidos con pagos y perfil crediticio
pub fn get_dashboard_metrics_from_enriched(enriched: &[EnrichedDealDto]) -> DashboardMetricsDto {
    let mut count_first = 0;
    let mut count_second = 0;
    let mut count_third = 0;
    let mut count_post_third = 0;
    let mut count_final = 0;
    let mut count_urgent = 0;
    let mut total_past_due = 0.0;
    let mut count_due_soon = 0;
    let mut active_accounts = 0;

    let mut total_portfolio_balance = 0.0;
    let mut total_principal_balance = 0.0;
    let mut total_interest_balance = 0.0;
    let mut total_contracted_monthly = 0.0;
    let mut capital_at_risk = 0.0;
    let mut total_pup_balance = 0.0;
    let mut count_paid_off = 0;
    let mut count_repossessed = 0;

    let mut tier_a_count = 0;
    let mut tier_b_count = 0;
    let mut tier_c_count = 0;

    let mut aging_current = 0;
    let mut aging_1_7 = 0;
    let mut aging_8_15 = 0;
    let mut aging_16_30 = 0;
    let mut aging_31_plus = 0;

    for item in enriched {
        let d = &item.deal;

        if d.status == DealStatus::PaidOff || d.status == DealStatus::Cancelled {
            count_paid_off += 1;
            continue;
        }
        if d.status == DealStatus::Repossessed || d.status == DealStatus::ChargedOff {
            count_repossessed += 1;
            continue;
        }

        active_accounts += 1;
        total_portfolio_balance += d.total_balance;
        total_principal_balance += d.principal_balance;
        total_interest_balance += d.interest_balance;
        total_contracted_monthly += d.contracted_payment;
        total_pup_balance += d.down_payment_balance;

        match item.reputation_tier {
            ReputationTier::TierA => tier_a_count += 1,
            ReputationTier::TierB => tier_b_count += 1,
            ReputationTier::TierC => tier_c_count += 1,
        }

        if d.due_amount <= 0.001 || d.days_past_due == 0 {
            aging_current += 1;
        } else if d.days_past_due <= 7 {
            aging_1_7 += 1;
        } else if d.days_past_due <= 15 {
            aging_8_15 += 1;
        } else if d.days_past_due <= 30 {
            aging_16_30 += 1;
        } else {
            aging_31_plus += 1;
        }

        match item.notice_level {
            NoticeLevel::FirstNotice => count_first += 1,
            NoticeLevel::SecondNotice => count_second += 1,
            NoticeLevel::ThirdNotice => count_third += 1,
            NoticeLevel::PostThirdNotice => {
                count_post_third += 1;
                count_urgent += 1;
            }
            NoticeLevel::FinalNotice => {
                count_final += 1;
                count_urgent += 1;
            }
            NoticeLevel::UpToDate => {
                if item.is_due_soon {
                    count_due_soon += 1;
                }
            }
        }

        if d.due_amount > 0.001 && d.days_past_due > 0 {
            total_past_due += d.due_amount;
            if item.reputation_tier == ReputationTier::TierC || d.days_past_due >= 10 {
                capital_at_risk += d.due_amount;
            }
        }
    }

    let collection_efficiency_rate = if total_contracted_monthly > 0.0 {
        let collected_effective = (total_contracted_monthly - total_past_due).max(0.0);
        ((collected_effective / total_contracted_monthly) * 100.0 * 10.0).round() / 10.0
    } else {
        100.0
    };

    let total_resolved = count_repossessed + count_paid_off;
    let repo_rate = if total_resolved > 0 {
        ((count_repossessed as f64 / total_resolved as f64) * 100.0 * 10.0).round() / 10.0
    } else {
        0.0
    };

    DashboardMetricsDto {
        total_accounts: active_accounts,
        count_first_notice: count_first,
        count_second_notice: count_second,
        count_third_notice: count_third,
        count_post_third_notice: count_post_third,
        count_final_notice: count_final,
        count_urgent_repo: count_urgent,
        total_past_due_amount: (total_past_due * 100.0).round() / 100.0,
        count_due_soon,
        total_portfolio_balance: (total_portfolio_balance * 100.0).round() / 100.0,
        total_principal_balance: (total_principal_balance * 100.0).round() / 100.0,
        total_interest_balance: (total_interest_balance * 100.0).round() / 100.0,
        total_contracted_monthly: (total_contracted_monthly * 100.0).round() / 100.0,
        collection_efficiency_rate,
        capital_at_risk: (capital_at_risk * 100.0).round() / 100.0,
        total_pup_balance: (total_pup_balance * 100.0).round() / 100.0,
        count_paid_off,
        count_repossessed,
        repo_rate,
        tier_a_count,
        tier_b_count,
        tier_c_count,
        aging_current,
        aging_1_7,
        aging_8_15,
        aging_16_30,
        aging_31_plus,
    }
}

/// Obtiene las métricas consolidadas del Dashboard para colecciones sin enriquecer
pub fn get_dashboard_metrics(
    deals: &[Deal],
    ref_date: Option<NaiveDate>,
    config: &NoticeConfig,
) -> DashboardMetricsDto {
    let today = ref_date.unwrap_or_else(|| Utc::now().date_naive());
    let enriched: Vec<EnrichedDealDto> = deals
        .iter()
        .map(|d| {
            let (tier, score, _) = calculate_reputation(d, &[]);
            let notice_level = d.get_notice_level_with_config(&tier, config);
            let grace = config.grace_for(&tier);
            let is_due_soon =
                notice_level == NoticeLevel::UpToDate && is_date_due_soon(&d.next_due_date, today);
            EnrichedDealDto {
                deal: d.clone(),
                notice_level,
                is_due_soon,
                active_arrangement: None,
                client_display_name: d.buyer_name.clone(),
                reputation_tier: tier,
                reputation_score: score,
                grace_days: grace,
            }
        })
        .collect();

    get_dashboard_metrics_from_enriched(&enriched)
}
