use serde::{Deserialize, Serialize};

/// Representa un alias o pagador frecuente vinculado a un Deal (ej. cónyuge, pariente, empresa)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PayerAlias {
    pub id: Option<i64>,
    /// Deal al que pertenece este alias
    pub deal_id: String,
    /// Nombre o texto identificador que figura en Zelle/Cash App
    pub alias_name: String,
    /// Relación o nota (ej. "Esposa de cliente", "Cuenta de trabajo")
    pub notes: Option<String>,
}
