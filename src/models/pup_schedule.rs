use serde::{Deserialize, Serialize};

/// Tipo de cuota dentro del cronograma financiero
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum InstallmentType {
    /// Pago inicial de entrega (Down Payment)
    DownPayment,
    /// Cuota corta semanal/quincenal de enganche (Pick-Up Payment)
    Pup,
    /// Cuota mensual fija de capital + intereses
    Monthly,
}

/// Representa una cuota individual en el cronograma de pagos (PUP / Mensualidad)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PupInstallment {
    pub id: Option<i64>,
    /// Identificador del Deal asociado
    pub deal_id: String,
    /// Número secuencial o identificador de semana (1, 2, 3...)
    pub sequence_num: i32,
    /// Fecha pactada para el vencimiento (YYYY-MM-DD)
    pub due_date: String,
    /// Monto base de la cuota
    pub amount: f64,
    /// Monto adicional por TAG/trámite de placas
    pub tag_amount: f64,
    /// Descripción o concepto (ej. "PUP 1 + TAG", "1st MONTHLY PAYMENT")
    pub description: String,
    /// Tipo de cuota
    pub installment_type: InstallmentType,
    /// Indica si la cuota ya fue liquidada
    pub is_paid: bool,
    /// Fecha en la que se efectuó el pago si aplica
    pub paid_date: Option<String>,
}

/// Contrato integral de PUP asociado a un Deal
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PupContract {
    pub deal_id: String,
    pub total_down_payment: f64,
    pub initial_down_paid: f64,
    pub frequency: String, // "weekly" o "biweekly"
    pub monthly_payment_amount: f64,
    pub first_monthly_date: String,
    pub installments: Vec<PupInstallment>,
}
