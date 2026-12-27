use serde::{Deserialize, Serialize};

/// Paquete o lote de cuentas cedidas a una agencia de cobranzas externa
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BulkPackage {
    pub id: i64,
    pub name: String,
    pub agency_name: String,
    pub status: String, // 'Active', 'Closed'
    pub notes: Option<String>,
    pub created_at: String,
}

/// Registro individual de un contrato/deal asignado a un paquete de Bulk
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BulkDealAssignment {
    pub id: i64,
    pub package_id: i64,
    pub deal_id: String,
    pub buyer_name: String,
    pub vehicle_desc: String,
    pub original_debt: f64,
    pub agreed_amount: f64,
    pub agreed_percentage: f64,
    pub status: String, // 'Active', 'Reverted', 'Settled'
    pub assigned_at: String,
    pub reverted_at: Option<String>,
    pub refund_amount: Option<f64>,
    pub notes: Option<String>,
}

/// Resumen financiero y operativo consolidado de un paquete de Bulk
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BulkPackageSummaryDto {
    pub id: i64,
    pub name: String,
    pub agency_name: String,
    pub status: String,
    pub notes: Option<String>,
    pub created_at: String,
    pub total_deals: usize,
    pub active_deals: usize,
    pub reverted_deals: usize,
    pub total_debt: f64,
    pub total_agreed_amount: f64,
    pub total_refunded_amount: f64,
    pub deals: Vec<BulkDealAssignment>,
}

/// Payload para crear un nuevo paquete de Bulk
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateBulkPackagePayload {
    pub name: String,
    pub agency_name: String,
    pub notes: Option<String>,
}

/// Payload para asignar un Deal a un paquete de Bulk
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssignDealToBulkPayload {
    pub package_id: i64,
    pub deal_id: String,
    pub agreed_amount: f64,
    pub agreed_percentage: f64,
    pub notes: Option<String>,
}

/// Resultado de la reversión de una cuenta de Bulk (Buy-Back)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RevertBulkDealResultDto {
    pub assignment_id: i64,
    pub deal_id: String,
    pub buyer_name: String,
    pub refund_amount: f64,
    pub reverted_at: String,
    pub message: String,
}
