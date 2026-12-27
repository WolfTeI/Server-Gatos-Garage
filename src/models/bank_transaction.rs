use serde::{Deserialize, Serialize};

/// Canal o método de la transacción bancaria detectado en el extracto
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum BankChannel {
    Zelle,
    CashApp,
    AtmDeposit,
    CardPaymentech,
    AchCollection,
    WireTransfer,
    Other,
}

/// Estado del procesamiento de reconciliación bancaria
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum ReconciliationStatus {
    /// Coincidencia exacta con cliente/deal o alias registrado (Score >= 85)
    AutoMatch,
    /// Coincidencia probable por monto o apellido parcial (Score 40..84)
    ProbableMatch,
    /// Depósito huérfano / no identificado (ATM, efectivo o pagador desconocido)
    Unmatched,
    /// Pago ya conciliado e impactado en las cuentas
    Applied,
    /// Marcado como no perteneciente a cobranzas BHPH (ej. gastos o ventas contado)
    Ignored,
    /// Transacción revertida / compensada por rechazo bancario ACH (Debit Return)
    Reversed,
}

/// Transacción individual extraída del extracto bancario de Chase
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BankTransaction {
    pub id: Option<i64>,
    /// Fecha de acreditación o posteo (YYYY-MM-DD)
    pub posting_date: String,
    /// Descripción textual completa del extracto
    pub raw_description: String,
    /// Monto acreditado
    pub amount: f64,
    /// Tipo/canal bancario detectado
    pub channel: BankChannel,
    /// Nombre del pagador extraído si aplica (ej. en transferencias Zelle)
    pub extracted_payer_name: Option<String>,
    /// Código de referencia bancaria o número de transacción
    pub reference_code: Option<String>,
    /// Deal sugerido o asignado para la imputación
    pub matched_deal_id: Option<String>,
    /// Nombre del cliente asignado
    pub matched_buyer_name: Option<String>,
    /// Nivel de confianza del emparejamiento (0 a 100)
    pub match_score: i32,
    /// Estado actual de la conciliación
    pub status: ReconciliationStatus,
    /// Propuesta de desglose automático si el depósito cubre múltiples contratos del mismo titular
    #[serde(default)]
    pub suggested_split: Option<SuggestedSplit>,
    /// ID del aviso de pago previo si la coincidencia provino de un comprobante
    #[serde(default)]
    pub matched_notice_id: Option<i64>,
    /// Nota o datos del aviso de pago previo sugerido
    #[serde(default)]
    pub notice_note: Option<String>,
}

/// Representa una propuesta de desglose automático para un depósito que cubre múltiples contratos
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SuggestedSplit {
    pub client_name: String,
    pub total_amount: f64,
    pub items: Vec<SuggestedSplitItem>,
}

/// Elemento individual de un desglose sugerido hacia un contrato específico
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SuggestedSplitItem {
    pub deal_id: String,
    pub buyer_name: String,
    pub vehicle_desc: String,
    pub amount: f64,
    pub note: String,
}
