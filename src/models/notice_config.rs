use serde::{Deserialize, Serialize};

use super::deal::{NoticeLevel, ReputationTier};

/// Límite máximo de días de mora aceptado para cualquier umbral de notice.
pub const MAX_NOTICE_DAY: i32 = 365;
/// Límite máximo de días de gracia por reputación.
pub const MAX_GRACE_DAYS: i32 = 30;
/// Largo máximo permitido para cada plantilla de mensaje (evita payloads abusivos).
pub const MAX_TEMPLATE_LEN: usize = 4000;

/// Configuración editable del módulo de Notices (umbrales de mora y textos de mensajes).
///
/// Cada `*_day` indica el día de mora (efectivo, ya descontada la gracia) a partir del cual
/// la cuenta pasa a ese nivel. Los textos admiten marcadores `{{marcador}}` que el frontend
/// reemplaza con los datos reales de la cuenta al generar el mensaje.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct NoticeConfig {
    pub first_day: i32,
    pub second_day: i32,
    pub third_day: i32,
    pub post_third_day: i32,
    pub final_day: i32,
    /// Días de gracia por reputación (A, B, C). 0 = sin tolerancia.
    pub grace_tier_a: i32,
    pub grace_tier_b: i32,
    pub grace_tier_c: i32,
    pub first_template: String,
    pub second_template: String,
    pub third_template: String,
    pub post_third_template: String,
    pub final_template: String,
}

const FEE_LINE: &str = "Please note that payments made via Payment Link are subject to a 3% processing fee, so keep this in mind when making your payment.";

impl Default for NoticeConfig {
    /// Valores por defecto según el criterio operativo de Ferni's Garage:
    /// First al día siguiente del vencimiento, Second al 3.er día, Third al 5.º día.
    fn default() -> Self {
        Self {
            first_day: 1,
            second_day: 3,
            third_day: 5,
            post_third_day: 8,
            final_day: 15,
            grace_tier_a: 0,
            grace_tier_b: 0,
            grace_tier_c: 0,
            first_template: format!(
                "‼️ First Notice ‼️\nGood morning,\nWe would like to remind you that your {{{{frequency}}}} payment of {{{{amount}}}}, due on {{{{due_date}}}}, remains outstanding.\n{FEE_LINE}\nOnce your payment has been processed, please share your confirmation here.\nIf you have any questions, please don't hesitate to contact us. Thank you."
            ),
            second_template: format!(
                "‼️ Second Notice ‼️\nGood morning,\nWe would like to remind you that the following amounts remain outstanding:\n•\t{{{{amount}}}} — {{{{account_desc}}}}\nTotal outstanding balance: {{{{amount}}}}\n{FEE_LINE}\nOnce your payment has been processed, please share your confirmation here.\nIf you have any questions, please don't hesitate to contact us. Thank you."
            ),
            third_template: format!(
                "‼️ Third Notice ‼️\nGood morning,\nWe would like to remind you that the following amounts remain outstanding:\n•\t{{{{amount}}}} — {{{{account_desc}}}}\nTotal outstanding balance: {{{{amount}}}}\nFailure to regularize your account constitutes a breach of your contract.\nPlease provide the exact date on which you will be making your payment.\n{FEE_LINE}\nIf you have any questions, please don't hesitate to contact us. Thank you."
            ),
            post_third_template: "Good morning,\nDespite multiple notices regarding your outstanding balance, we have not received your payment.\nPlease be advised that the following amounts remain outstanding:\n•\t{{amount}} — {{account_desc}}\nTotal outstanding balance: {{amount}}\nFailure to regularize your account constitutes a breach of your contract.\nPlease provide the exact date on which you will be making your payment.\nIf you have any questions, please don't hesitate to contact us. Thank you.".to_string(),
            final_template: "‼️ Final Notice ‼️\nGood morning,\nThis is our final notice regarding your outstanding balance:\n•\t{{amount}} — {{account_desc}}\nTotal outstanding balance: {{amount}}\nIf payment is not received immediately, we will be forced to take further action in accordance with your contract.\nPlease contact us today to regularize your account.\nThank you.".to_string(),
        }
    }
}

impl NoticeConfig {
    /// Días de gracia aplicables según la reputación del cliente.
    pub fn grace_for(&self, tier: &ReputationTier) -> i32 {
        match tier {
            ReputationTier::TierA => self.grace_tier_a,
            ReputationTier::TierB => self.grace_tier_b,
            ReputationTier::TierC => self.grace_tier_c,
        }
    }

    /// Determina el nivel de notice a partir de los días de mora efectivos (mora real - gracia).
    /// Devuelve `UpToDate` si todavía no se alcanzó el umbral del primer notice.
    pub fn level_for(&self, effective_delay: i32) -> NoticeLevel {
        if effective_delay >= self.final_day {
            NoticeLevel::FinalNotice
        } else if effective_delay >= self.post_third_day {
            NoticeLevel::PostThirdNotice
        } else if effective_delay >= self.third_day {
            NoticeLevel::ThirdNotice
        } else if effective_delay >= self.second_day {
            NoticeLevel::SecondNotice
        } else if effective_delay >= self.first_day {
            NoticeLevel::FirstNotice
        } else {
            NoticeLevel::UpToDate
        }
    }

    /// Valida coherencia de umbrales, gracias y textos. Devuelve un mensaje genérico apto para la UI.
    pub fn validate(&self) -> Result<(), String> {
        let days = [
            self.first_day,
            self.second_day,
            self.third_day,
            self.post_third_day,
            self.final_day,
        ];
        if days.iter().any(|d| *d < 1 || *d > MAX_NOTICE_DAY) {
            return Err(format!("Los días de cada notice deben estar entre 1 y {}.", MAX_NOTICE_DAY));
        }
        if days.windows(2).any(|w| w[0] >= w[1]) {
            return Err("Los días deben ser estrictamente crecientes: First < Second < Third < Post-Third < Final.".to_string());
        }
        let graces = [self.grace_tier_a, self.grace_tier_b, self.grace_tier_c];
        if graces.iter().any(|g| *g < 0 || *g > MAX_GRACE_DAYS) {
            return Err(format!("Los días de gracia deben estar entre 0 y {}.", MAX_GRACE_DAYS));
        }
        let templates = [
            &self.first_template,
            &self.second_template,
            &self.third_template,
            &self.post_third_template,
            &self.final_template,
        ];
        if templates.iter().any(|t| t.trim().is_empty()) {
            return Err("Ningún texto de notice puede quedar vacío.".to_string());
        }
        if templates.iter().any(|t| t.chars().count() > MAX_TEMPLATE_LEN) {
            return Err(format!("Cada texto admite hasta {} caracteres.", MAX_TEMPLATE_LEN));
        }
        Ok(())
    }
}
