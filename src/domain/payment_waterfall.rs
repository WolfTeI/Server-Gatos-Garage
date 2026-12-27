use chrono::{Datelike, Duration, NaiveDate};

/// Retorna la cantidad de días de un mes y año determinado
pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// Proyecta una fecha de vencimiento que haya quedado en el pasado hacia el ciclo operativo actual
pub fn align_due_date_to_current_cycle(
    deal_date: &str,
    orig_due_date: &str,
    days_past_due: i32,
    due_amount: f64,
    reference_date: NaiveDate,
) -> String {
    let orig_date = match NaiveDate::parse_from_str(orig_due_date, "%Y-%m-%d") {
        Ok(d) => d,
        Err(_) => return orig_due_date.to_string(),
    };

    // Si el cliente tiene mora activa reconocida en el corte de DealerCenter,
    // su vencimiento canónico es la fecha del reporte (Run Date) menos los días de mora exactos
    if days_past_due > 0 && due_amount > 0.001 {
        let past_date = reference_date - Duration::days(days_past_due as i64);
        return past_date.format("%Y-%m-%d").to_string();
    }

    // Si la fecha original ya es posterior o igual a la fecha de corte de referencia, se mantiene intacta
    if orig_date >= reference_date {
        return orig_due_date.to_string();
    }

    // 2. Si está al día (ACTIVE): proyectar al próximo ciclo en el horizonte actual
    let cadence_days = detect_cadence_days(deal_date, orig_due_date);
    let orig_day = orig_date.day();

    if cadence_days >= 25 {
        // Mensual: mantener el día del mes pactado en el contrato (ej: día 18)
        let cur_year = reference_date.year();
        let cur_month = reference_date.month();

        // Evaluar fecha en el mes en curso
        let safe_day = orig_day.min(days_in_month(cur_year, cur_month));
        let this_month = NaiveDate::from_ymd_opt(cur_year, cur_month, safe_day).unwrap_or(reference_date);

        if this_month >= reference_date {
            this_month.format("%Y-%m-%d").to_string()
        } else {
            // Si el día ya pasó este mes, vence el mes siguiente
            let (next_y, next_m) = if cur_month == 12 {
                (cur_year + 1, 1)
            } else {
                (cur_year, cur_month + 1)
            };
            let next_safe_day = orig_day.min(days_in_month(next_y, next_m));
            let next_date = NaiveDate::from_ymd_opt(next_y, next_m, next_safe_day).unwrap_or(reference_date);
            next_date.format("%Y-%m-%d").to_string()
        }
    } else {
        // Quincenal o semanal: avanzar por múltiplos de la cadencia
        let mut cur = orig_date;
        while cur < reference_date {
            cur += Duration::days(cadence_days);
        }
        cur.format("%Y-%m-%d").to_string()
    }
}

/// Resultado del cálculo contable de la cascada de imputación de pagos
#[derive(Debug, Clone, PartialEq)]
pub struct PaymentWaterfallResult {
    /// Nuevo monto exigible (due_amount) de la cuenta
    pub new_due_amount: f64,
    /// Días de atraso recalculados
    pub new_days_past_due: i32,
    /// Estado del contrato ("ACTIVE", "DELINQUENT" o "PAID_OFF")
    pub new_status: &'static str,
    /// Cantidad de cuotas restantes
    pub new_remaining_payments: i32,
    /// Nueva fecha de vencimiento proyectada (YYYY-MM-DD)
    pub new_next_due_date: String,
    /// Monto de excedente que se descontó de la próxima cuota
    pub surplus_discount_applied: f64,
    /// Cantidad de ciclos de vencimiento avanzados
    pub cycles_advanced: i32,
    /// Nota descriptiva opcional para auditoría contable
    pub audit_note: Option<String>,
}

/// Avanza una fecha en formato YYYY-MM-DD una cantidad de ciclos dada según los días de cadencia
pub fn advance_date_by_cycles(date_str: &str, cycles: i32, cadence_days: i64) -> String {
    if cycles <= 0 {
        return date_str.to_string();
    }
    if let Ok(d) = NaiveDate::parse_from_str(date_str, "%Y-%m-%d") {
        let new_d = d + Duration::days(cadence_days * cycles as i64);
        new_d.format("%Y-%m-%d").to_string()
    } else {
        date_str.to_string()
    }
}

/// Mapea una frecuencia de pago textual a días de cadencia (Semanal = 7, Quincenal = 14, Mensual = 30)
pub fn frequency_to_cadence_days(freq: Option<&str>) -> i64 {
    match freq.map(|s| s.to_uppercase()).as_deref() {
        Some("WEEKLY") => 7,
        Some("BIWEEKLY") | Some("BI-WEEKLY") => 14,
        Some("MONTHLY") => 30,
        _ => 14, // BHPH estándar por defecto: quincenal (14 días)
    }
}

/// Detecta la cadencia aproximada en días entre la apertura del deal y el primer vencimiento
pub fn detect_cadence_days(deal_date: &str, next_due_date: &str) -> i64 {
    if let (Ok(d1), Ok(d2)) = (
        NaiveDate::parse_from_str(deal_date, "%Y-%m-%d"),
        NaiveDate::parse_from_str(next_due_date, "%Y-%m-%d"),
    ) {
        let diff = (d2 - d1).num_days().abs();
        if (24..=55).contains(&diff) {
            return 30; // Mensual (primera cuota habitual a 30-50 días)
        }
        if (10..=23).contains(&diff) {
            return 14; // Quincenal estándar BHPH
        }
        if (5..=9).contains(&diff) {
            return 7; // Semanal
        }
    }
    14 // Por defecto en BHPH: quincenal (14 días)
}

/// Aplica la regla contable de cascada de imputación de pagos:
/// 1. Si posee deuda atrasada o saldo vencido, se cubre primero la deuda.
/// 2. Se cubre la suma actual exigible del período.
/// 3. Si sobra dinero (pago superior), el excedente se descuenta de la cuota próxima y se avanza el ciclo.
pub fn calculate_payment_waterfall(
    payment_amount: f64,
    contracted_pmt: f64,
    curr_due: f64,
    total_balance: f64,
    days_pd: i32,
    rem_pmts: i32,
    curr_next_due_date: &str,
    cadence_days: i64,
) -> PaymentWaterfallResult {
    let base_date = curr_next_due_date.to_string();

    // Caso de liquidación total (Pay-Off): si el pago cancela todo el saldo restante
    let new_total = (total_balance - payment_amount).max(0.0);
    if new_total <= 0.001 {
        return PaymentWaterfallResult {
            new_due_amount: 0.0,
            new_days_past_due: 0,
            new_status: "PAID_OFF",
            new_remaining_payments: 0,
            new_next_due_date: base_date,
            surplus_discount_applied: 0.0,
            cycles_advanced: 1,
            audit_note: Some("Contrato cancelado y liquidado por pago total (Pay-Off). Saldo en $0.".to_string()),
        };
    }

    let total_owed = curr_due.max(0.0);

    // Caso A: Pago menor o igual a lo actualmente exigible (no genera excedente)
    if payment_amount <= total_owed {
        let new_due = (total_owed - payment_amount).max(0.0);

        if new_due <= 0.001 {
            // Pagó el 100% de lo exigible actual
            let new_date = advance_date_by_cycles(&base_date, 1, cadence_days);
            let remaining = (rem_pmts - 1).max(0);
            return PaymentWaterfallResult {
                new_due_amount: 0.0,
                new_days_past_due: 0,
                new_status: "ACTIVE",
                new_remaining_payments: remaining,
                new_next_due_date: new_date,
                surplus_discount_applied: 0.0,
                cycles_advanced: 1,
                audit_note: None,
            };
        } else {
            // Pago parcial: no cubre todo lo adeudado, la fecha no avanza
            let new_status = if days_pd > 0 { "DELINQUENT" } else { "ACTIVE" };
            return PaymentWaterfallResult {
                new_due_amount: (new_due * 100.0).round() / 100.0,
                new_days_past_due: days_pd,
                new_status,
                new_remaining_payments: rem_pmts,
                new_next_due_date: base_date,
                surplus_discount_applied: 0.0,
                cycles_advanced: 0,
                audit_note: None,
            };
        }
    }

    // Caso B: Pago superior a lo exigible (sobrante > 0)
    // Cubrió toda la deuda previa y suma actual: mora blanqueada a 0
    let mut surplus = payment_amount - total_owed;
    let mut cycles = if total_owed > 0.0 { 1 } else { 0 };

    // Si el contrato tiene cuota pactada y el excedente cubre cuotas completas adicionales
    if contracted_pmt > 0.0 {
        while surplus >= contracted_pmt - 0.001 {
            surplus -= contracted_pmt;
            cycles += 1;
        }
    }

    let remaining = (rem_pmts - cycles).max(0);
    let new_date = advance_date_by_cycles(&base_date, cycles, cadence_days);

    // Si aún sobra dinero, se descuenta de la cuota próxima
    if surplus > 0.001 && contracted_pmt > 0.0 {
        let discounted_next_due = (contracted_pmt - surplus).max(0.0);
        let rounded_due = (discounted_next_due * 100.0).round() / 100.0;
        let rounded_surplus = (surplus * 100.0).round() / 100.0;

        let note = format!(
            "Excedente de pago aplicado: Se descontaron ${:.2} de la cuota próxima (${:.2}). Nuevo saldo exigible: ${:.2} para el vencimiento {}.",
            rounded_surplus, contracted_pmt, rounded_due, new_date
        );

        PaymentWaterfallResult {
            new_due_amount: rounded_due,
            new_days_past_due: 0,
            new_status: "ACTIVE",
            new_remaining_payments: remaining,
            new_next_due_date: new_date,
            surplus_discount_applied: rounded_surplus,
            cycles_advanced: cycles,
            audit_note: Some(note),
        }
    } else {
        // Cubrió cuotas exactas, la próxima cuota no tiene deuda generada aún (saldo 0 hasta vencimiento)
        PaymentWaterfallResult {
            new_due_amount: 0.0,
            new_days_past_due: 0,
            new_status: "ACTIVE",
            new_remaining_payments: remaining,
            new_next_due_date: new_date,
            surplus_discount_applied: 0.0,
            cycles_advanced: cycles,
            audit_note: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_partial_payment_leaves_delinquent() {
        // Debe $650 con 15 días de mora, paga $500
        let res = calculate_payment_waterfall(500.0, 400.0, 650.0, 10000.0, 15, 30, "2026-10-02", 14);
        assert_eq!(res.new_due_amount, 150.0);
        assert_eq!(res.new_days_past_due, 15);
        assert_eq!(res.new_status, "DELINQUENT");
        assert_eq!(res.new_remaining_payments, 30);
        assert_eq!(res.new_next_due_date, "2026-10-02");
        assert_eq!(res.cycles_advanced, 0);
    }

    #[test]
    fn test_exact_payment_clears_cycle() {
        // Debe $400 al día, paga $400
        let res = calculate_payment_waterfall(400.0, 400.0, 400.0, 10000.0, 0, 30, "2026-10-02", 14);
        assert_eq!(res.new_due_amount, 0.0);
        assert_eq!(res.new_days_past_due, 0);
        assert_eq!(res.new_status, "ACTIVE");
        assert_eq!(res.new_remaining_payments, 29);
        assert_eq!(res.new_next_due_date, "2026-10-16");
        assert_eq!(res.cycles_advanced, 1);
    }

    #[test]
    fn test_surplus_without_debt_discounts_next_installment() {
        // Sin deuda, cuota $400, paga $600 (sobran $200)
        let res = calculate_payment_waterfall(600.0, 400.0, 400.0, 10000.0, 0, 30, "2026-10-02", 14);
        assert_eq!(res.new_due_amount, 200.0); // 400 - 200 = 200
        assert_eq!(res.new_days_past_due, 0);
        assert_eq!(res.new_status, "ACTIVE");
        assert_eq!(res.new_remaining_payments, 29);
        assert_eq!(res.new_next_due_date, "2026-10-16");
        assert_eq!(res.surplus_discount_applied, 200.0);
        assert!(res.audit_note.is_some());
    }

    #[test]
    fn test_delinquent_with_surplus_covers_debt_then_current_then_discounts_next() {
        // Debe $650 (mora + actual) con 10 días mora, paga $800
        // Cubre los $650, sobran $150. Próxima cuota $400 - $150 = $250
        let res = calculate_payment_waterfall(800.0, 400.0, 650.0, 10000.0, 10, 30, "2026-10-02", 14);
        assert_eq!(res.new_due_amount, 250.0);
        assert_eq!(res.new_days_past_due, 0);
        assert_eq!(res.new_status, "ACTIVE");
        assert_eq!(res.new_remaining_payments, 29);
        assert_eq!(res.new_next_due_date, "2026-10-16");
        assert_eq!(res.surplus_discount_applied, 150.0);
    }

    #[test]
    fn test_two_full_installments_paid() {
        // Debe $400, paga $800
        let res = calculate_payment_waterfall(800.0, 400.0, 400.0, 10000.0, 0, 30, "2026-10-02", 14);
        assert_eq!(res.new_due_amount, 0.0);
        assert_eq!(res.new_days_past_due, 0);
        assert_eq!(res.new_status, "ACTIVE");
        assert_eq!(res.new_remaining_payments, 28);
        assert_eq!(res.new_next_due_date, "2026-10-30"); // 14 * 2 = 28 días
        assert_eq!(res.cycles_advanced, 2);
    }

    #[test]
    fn test_pay_off_settlement() {
        // Saldo total $500, cliente paga $500
        let res = calculate_payment_waterfall(500.0, 400.0, 400.0, 500.0, 0, 2, "2026-10-02", 14);
        assert_eq!(res.new_status, "PAID_OFF");
        assert_eq!(res.new_due_amount, 0.0);
        assert_eq!(res.new_remaining_payments, 0);
    }

    #[test]
    fn test_align_due_date_to_current_cycle() {
        let ref_date = NaiveDate::from_ymd_opt(2026, 10, 7).unwrap();

        // 1. Caso Hugueson Baptiste: activo, día 18 pactado, fecha original 2020-03-18 -> se alinea a 2026-10-18
        let aligned_active = align_due_date_to_current_cycle(
            "2020-02-04",
            "2020-03-18",
            0,
            0.0,
            ref_date,
        );
        assert_eq!(aligned_active, "2026-10-18");

        // 2. Caso cuenta en mora: 5 días de mora -> ref_date - 5 días = 2026-10-02
        let aligned_mora = align_due_date_to_current_cycle(
            "2020-08-29",
            "2020-09-19",
            5,
            105.0,
            ref_date,
        );
        assert_eq!(aligned_mora, "2026-10-02");

        // 3. Caso fecha ya en horizonte 2026 -> se preserva intacta
        let aligned_future = align_due_date_to_current_cycle(
            "2026-05-01",
            "2026-11-15",
            0,
            0.0,
            ref_date,
        );
        assert_eq!(aligned_future, "2026-11-15");
    }
}
