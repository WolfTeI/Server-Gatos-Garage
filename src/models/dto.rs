use serde::{Deserialize, Serialize};
use super::deal::{Deal, NoticeLevel};
use super::arrangement::PaymentArrangement;
use super::payment::SplitPaymentItem;

/// Métricas e indicadores consolidados para el Dashboard principal
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DashboardMetricsDto {
    pub total_accounts: usize,
    pub count_first_notice: usize,
    pub count_second_notice: usize,
    pub count_third_notice: usize,
    pub count_post_third_notice: usize,
    pub count_final_notice: usize,
    pub count_urgent_repo: usize,
    pub total_past_due_amount: f64,
    pub count_due_soon: usize,
    // Métricas ejecutivas y de cartera financiada
    pub total_portfolio_balance: f64,
    pub total_principal_balance: f64,
    pub total_interest_balance: f64,
    pub total_contracted_monthly: f64,
    pub collection_efficiency_rate: f64,
    pub capital_at_risk: f64,
    pub total_pup_balance: f64,
    pub count_paid_off: usize,
    pub count_repossessed: usize,
    pub repo_rate: f64,
    // Distribución por perfil de riesgo
    pub tier_a_count: usize,
    pub tier_b_count: usize,
    pub tier_c_count: usize,
    // Antigüedad de la mora (Aging Buckets)
    pub aging_current: usize,
    pub aging_1_7: usize,
    pub aging_8_15: usize,
    pub aging_16_30: usize,
    pub aging_31_plus: usize,
}

/// Deal con datos complementarios para visualización en tablas y tarjetas
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnrichedDealDto {
    #[serde(flatten)]
    pub deal: Deal,
    pub notice_level: NoticeLevel,
    pub is_due_soon: bool,
    pub active_arrangement: Option<PaymentArrangement>,
    pub client_display_name: String,
    pub reputation_tier: super::deal::ReputationTier,
    pub reputation_score: u32,
    pub grace_days: i32,
}

/// Datos estructurados y oficiales para la emisión e impresión de recibos (100% en inglés)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfficialReceiptDto {
    pub receipt_number: String,
    pub dealership_name: String,
    pub dealership_address: String,
    pub dealership_phone: String,
    pub receipt_date: String,
    pub deal_id: String,
    pub customer_name: String,
    pub vehicle_info: String,
    pub vin: String,
    pub amount_paid: f64,
    pub payment_method: String,
    pub reference_code: String,
    pub remaining_balance: f64,
    pub next_payment_due_date: String,
    pub next_payment_due_amount: f64,
    pub status_message: String,
}

/// Payload para confirmar la aplicación de transacciones bancarias conciliadas
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfirmReconciliationPayload {
    pub transaction_id: i64,
    pub deal_id: String,
    pub custom_amount: Option<f64>,
    pub save_as_alias: bool,
    pub alias_name: Option<String>,
}

/// Payload para dividir un depósito y aplicarlo a múltiples Deals
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplySplitPayload {
    pub transaction_id: i64,
    pub items: Vec<SplitPaymentItem>,
}

/// Resumen mensual de recaudación para gráficos fintech y comparativas
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonthlyRevenueDto {
    pub month: String, // YYYY-MM
    pub total_collected: f64,
    pub expected_amount: f64,
    pub payments_count: usize,
    pub zelle_amount: f64,
    pub cash_amount: f64,
    pub card_amount: f64,
    pub other_amount: f64,
}

/// Registro individual de cobro para el reporte mensual oficial
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaymentReportItemDto {
    pub payment_id: i64,
    pub payment_date: String,
    pub deal_id: String,
    pub buyer_name: String,
    pub vehicle_desc: String,
    pub amount: f64,
    pub payment_method: String,
    pub reference: String,
    pub payer_name: String,
}

/// Estado de cuenta y reporte mensual consolidado listo para exportación e impresión en PDF
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonthlyFinancialReportDto {
    pub month: String,
    pub generated_at: String,
    pub dealership_name: String,
    pub dealership_address: String,
    pub dealership_phone: String,
    pub total_collected: f64,
    pub payments_count: usize,
    pub zelle_total: f64,
    pub cash_total: f64,
    pub card_total: f64,
    pub other_total: f64,
    pub payments: Vec<PaymentReportItemDto>,
}

