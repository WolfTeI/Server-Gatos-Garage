use serde::{Deserialize, Serialize};

/// Registro de un pago aplicado efectivamente a una cuenta BHPH
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Payment {
    pub id: Option<i64>,
    /// Deal al que se imputa el pago
    pub deal_id: String,
    /// ID de la transacción bancaria de origen si proviene de conciliación
    pub bank_transaction_id: Option<i64>,
    /// Fecha en que se efectuó el pago (YYYY-MM-DD)
    pub payment_date: String,
    /// Monto neto aplicado a la deuda
    pub amount: f64,
    /// Método de pago utilizado (Zelle, Cash App, ATM Cash, Credit Card, ACH, etc.)
    pub payment_method: String,
    /// Referencia bancaria o nota de comprobante
    pub reference: String,
    /// Nombre de quien figura realizando el pago
    pub payer_name: String,
    /// Indica si ya se emitió e imprimió el recibo de pago
    pub receipt_issued: bool,
    /// Fecha de creación del registro
    pub created_at: Option<String>,
}

/// Elemento individual para desglose de pagos múltiples (Split)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SplitPaymentItem {
    pub deal_id: String,
    pub amount: f64,
    pub payer_name: Option<String>,
    pub note: Option<String>,
}
