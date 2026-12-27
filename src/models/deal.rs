use serde::{Deserialize, Serialize};

/// Nivel de aviso de mora según los días de atraso
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum NoticeLevel {
    /// Primer aviso de mora (umbral configurable en `NoticeConfig`)
    FirstNotice,
    /// Segundo aviso de mora (umbral configurable)
    SecondNotice,
    /// Tercer aviso de mora (umbral configurable)
    ThirdNotice,
    /// Aviso posterior al tercero (umbral configurable)
    PostThirdNotice,
    /// Aviso final previo a acciones de recupero (umbral configurable)
    FinalNotice,
    /// Al día (sin mora)
    UpToDate,
}

/// Estado de la cuenta BHPH
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum DealStatus {
    Active,
    Delinquent,
    InRepo,
    Repossessed,
    ChargedOff,
    PaidOff,
    Cancelled,
    Bulk,
}

impl Default for DealStatus {
    fn default() -> Self {
        DealStatus::Active
    }
}

/// Entidad principal que representa una cuenta financiada (Deal BHPH)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Deal {
    /// Número o identificador de cuenta de DealerCenter (ej. "415", "575")
    pub deal_id: String,
    /// Nombre completo del comprador
    pub buyer_name: String,
    /// Teléfono de contacto
    pub phone: Option<String>,
    /// Correo electrónico
    pub email: Option<String>,
    /// Descripción del vehículo (Año, Marca, Modelo)
    pub vehicle_desc: String,
    /// Número de inventario (Stock No)
    pub stock_no: Option<String>,
    /// VIN del vehículo
    pub vin: Option<String>,
    /// Fecha de apertura del deal (YYYY-MM-DD)
    pub deal_date: String,
    /// Saldo de capital restante (Principal Balance)
    pub principal_balance: f64,
    /// Saldo de intereses restante (Interest Balance)
    pub interest_balance: f64,
    /// Saldo total restante
    pub total_balance: f64,
    /// Cuota regular mensual pactada
    pub contracted_payment: f64,
    /// Monto actualmente exigible o vencido (Due Amount)
    pub due_amount: f64,
    /// Fecha del próximo vencimiento (YYYY-MM-DD)
    pub next_due_date: String,
    /// Días de atraso en el pago
    pub days_past_due: i32,
    /// Cantidad de pagos restantes
    pub remaining_payments: i32,
    /// Saldo pendiente del enganche / Side note (Down Balance)
    pub down_payment_balance: f64,
    /// Estado actual de la cuenta
    pub status: DealStatus,
    /// Compañía aseguradora (ej. Kemper, Progressive, Direct General)
    #[serde(default)]
    pub insurance_company: Option<String>,
    /// Número de póliza de seguro
    #[serde(default)]
    pub insurance_policy_no: Option<String>,
    /// Fecha de vencimiento o próximo pago de póliza (YYYY-MM-DD)
    #[serde(default)]
    pub insurance_due_date: Option<String>,
    /// Estado del seguro (Active, DueSoon, Expired, Canceled)
    #[serde(default)]
    pub insurance_status: Option<String>,
    /// Frecuencia de pago pactada (WEEKLY, BIWEEKLY, MONTHLY)
    #[serde(default)]
    pub payment_frequency: Option<String>,
    /// Enlace de invitación al grupo de WhatsApp del contrato (ej. https://chat.whatsapp.com/...)
    #[serde(default)]
    pub whatsapp_group_url: Option<String>,
}

impl Default for Deal {
    fn default() -> Self {
        Self {
            deal_id: String::new(),
            buyer_name: String::new(),
            phone: None,
            email: None,
            vehicle_desc: String::new(),
            stock_no: None,
            vin: None,
            deal_date: String::new(),
            principal_balance: 0.0,
            interest_balance: 0.0,
            total_balance: 0.0,
            contracted_payment: 0.0,
            due_amount: 0.0,
            next_due_date: String::new(),
            days_past_due: 0,
            remaining_payments: 0,
            down_payment_balance: 0.0,
            status: DealStatus::Active,
            insurance_company: None,
            insurance_policy_no: None,
            insurance_due_date: None,
            insurance_status: Some("Active".to_string()),
            payment_frequency: Some("BIWEEKLY".to_string()),
            whatsapp_group_url: None,
        }
    }
}

/// Nivel de reputación crediticia y cumplimiento de pagos del cliente BHPH
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum ReputationTier {
    /// Nivel A (Cumplidor / VIP): Paga en término o antes (90%+ cumplimiento)
    TierA,
    /// Nivel B (Regular): Demoras menores esporádicas (1 a 4 días)
    TierB,
    /// Nivel C (Alto Riesgo / Crónico): Morosidad severa o reiterada
    TierC,
}

impl Default for ReputationTier {
    fn default() -> Self {
        ReputationTier::TierB
    }
}

impl Deal {
    /// Retorna los días de margen de gracia o tolerancia según el nivel de reputación del cliente
    pub fn get_grace_days(tier: &ReputationTier) -> i32 {
        match tier {
            ReputationTier::TierA => 4, // 4 días de tolerancia
            ReputationTier::TierB => 2, // 2 días de tolerancia
            ReputationTier::TierC => 0, // 0 días de tolerancia (seguimiento prioritario)
        }
    }

    /// Calcula el nivel de aviso de mora usando la configuración de Notices vigente.
    ///
    /// Refactor: antes los umbrales estaban fijos en el código (y desalineados con el frontend);
    /// ahora salen de `NoticeConfig`, que es la única fuente de verdad configurable por el usuario.
    pub fn get_notice_level_with_config(
        &self,
        tier: &ReputationTier,
        config: &super::notice_config::NoticeConfig,
    ) -> NoticeLevel {
        if self.due_amount <= 0.001 {
            return NoticeLevel::UpToDate;
        }
        let effective_delay = self.days_past_due - config.grace_for(tier);
        config.level_for(effective_delay)
    }
}

/// Comprobante de pago reciente asociado a un Deal para auditoría contable
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscrepancyPaymentProof {
    pub payment_id: i64,
    pub amount: f64,
    pub payment_date: String,
    pub payment_method: String,
    pub reference: String,
}

/// Discrepancia contable detectada entre el estado vivo del sistema y un nuevo corte de DealerCenter
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DealDiscrepancy {
    pub deal_id: String,
    pub buyer_name: String,
    pub current_due_amount: f64,
    pub imported_due_amount: f64,
    pub current_days_past_due: i32,
    pub imported_days_past_due: i32,
    pub current_next_due_date: String,
    pub imported_next_due_date: String,
    #[serde(default)]
    pub recent_payments: Vec<DiscrepancyPaymentProof>,
    #[serde(default)]
    pub is_justified_by_local_payment: bool,
    #[serde(default)]
    pub possible_direct_dealer_payment: bool,
    #[serde(default)]
    pub audit_note: String,
    #[serde(default)]
    pub payment_frequency: Option<String>,
    #[serde(default)]
    pub contracted_payment: f64,
}

/// Cuenta que figuraba activa en la base local pero ya no aparece en el reporte de cuentas activas de DealerCenter
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissingDealDiscrepancy {
    pub deal_id: String,
    pub buyer_name: String,
    pub vehicle_desc: String,
    pub total_balance: f64,
    pub due_amount: f64,
    pub days_past_due: i32,
    pub current_status: String,
}

/// Resultado de la persistencia de un lote de Deals protegiendo la mora viva de cuentas existentes
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchSaveResult {
    pub total_processed: usize,
    pub new_inserted: usize,
    pub existing_preserved: usize,
    pub discrepancies: Vec<DealDiscrepancy>,
    pub missing_deals: Vec<MissingDealDiscrepancy>,
}

