use serde::{Deserialize, Serialize};

/// Estado de la promesa o arreglo de pago acordado con el deudor
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum ArrangementStatus {
    PendingContact,
    AgreementReached,
    PaymentPromise,
    NoAnswer,
    PartialPayment,
}

impl Default for ArrangementStatus {
    fn default() -> Self {
        ArrangementStatus::PaymentPromise
    }
}

/// Registro de promesa de pago o arreglo acordado
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaymentArrangement {
    pub id: Option<i64>,
    pub deal_id: String,
    pub status: ArrangementStatus,
    pub note: String,
    pub promise_date: Option<String>,
    pub created_at: String,
}
