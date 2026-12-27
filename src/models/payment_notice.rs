use serde::{Deserialize, Serialize};

/// Aviso previo o comprobante de pago enviado por el cliente (WhatsApp, Cash App, Zelle de tercero)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaymentNotice {
    /// Identificador único del aviso
    pub id: Option<i64>,
    /// Identificador del Deal asociado
    pub deal_id: String,
    /// Monto avisado en el comprobante
    pub amount: f64,
    /// Canal o medio de pago (ej. "Cash App", "Zelle", "Depósito ATM", "Transferencia")
    pub channel: String,
    /// Nombre del remitente que figura en el comprobante
    pub payer_name: Option<String>,
    /// Nota o referencia ingresada por el cliente o el operador
    pub reference_note: Option<String>,
    /// Fecha del comprobante o aviso (YYYY-MM-DD)
    pub notice_date: String,
    /// Imagen del comprobante (Base64 data URL o ruta local)
    pub image_data: Option<String>,
    /// Estado del aviso: "Pending", "Matched" o "Dismissed"
    pub status: String,
    /// ID de la transacción bancaria vinculada al conciliar
    pub matched_bank_tx_id: Option<i64>,
    /// ID del pago contable registrado directamente en la tabla payments
    pub payment_id: Option<i64>,
    /// Fecha y hora de creación del registro
    pub created_at: Option<String>,
    /// Nombre del comprador asociado para visualización en UI
    pub buyer_name: Option<String>,
    /// Descripción del vehículo asociado para visualización en UI
    pub vehicle_desc: Option<String>,
}
