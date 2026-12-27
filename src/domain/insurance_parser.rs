use calamine::{Reader, Xlsx, open_workbook_from_rs, Data};
use std::io::Cursor;
use serde::{Deserialize, Serialize};

/// Registro individual de póliza de seguro y datos de vehículo importado desde Excel
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InsuranceRecord {
    /// Número de contrato o deal (ej: "174", "180")
    pub deal_id: String,
    /// Nombre del cliente según la planilla
    pub client_name: String,
    /// Nombre de la compañía aseguradora (ej: "KEMPER", "United Automobile")
    pub insurance_company: String,
    /// Número identificador de la póliza
    pub policy_no: String,
    /// Código VIN de 17 caracteres del vehículo
    pub vin: String,
}

/// Resultado consolidado de la ingesta y enriquecimiento de pólizas y VINs
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InsuranceImportResult {
    /// Total de filas procesadas del archivo Excel
    pub total_rows: usize,
    /// Cantidad de cuentas encontradas y actualizadas en la base de datos
    pub updated_deals: usize,
    /// Cantidad de vehículos cuyo VIN fue completado o enriquecido
    pub vins_updated: usize,
    /// Lista de contratos que no se encontraron en el sistema
    pub not_found_deals: Vec<String>,
}

/// Convierte una celda de Calamine a un String limpio
fn cell_to_string(data: &Data) -> String {
    match data {
        Data::String(s) => s.trim().to_string(),
        Data::Float(f) => {
            if f.fract() == 0.0 {
                format!("{:.0}", f)
            } else {
                f.to_string()
            }
        }
        Data::Int(i) => i.to_string(),
        Data::DateTime(dt) => dt.to_string(),
        Data::DateTimeIso(s) => s.trim().to_string(),
        Data::DurationIso(s) => s.trim().to_string(),
        Data::Bool(b) => b.to_string(),
        Data::Error(_) | Data::Empty => String::new(),
    }
}

/// Parsea un archivo Excel (.xlsx / .xls) de seguros directamente desde un buffer binario en memoria
pub fn parse_insurance_excel(bytes: &[u8]) -> Result<Vec<InsuranceRecord>, String> {
    let cursor = Cursor::new(bytes);
    let mut workbook: Xlsx<_> = open_workbook_from_rs(cursor)
        .map_err(|e| format!("Error al abrir archivo Excel con motor nativo de Rust: {}", e))?;

    let sheet_names = workbook.sheet_names().to_vec();
    if sheet_names.is_empty() {
        return Err("El archivo Excel no contiene ninguna hoja de cálculo válida.".to_string());
    }

    let first_sheet = sheet_names[0].clone();
    let range = workbook
        .worksheet_range(&first_sheet)
        .map_err(|e| format!("Error al leer hoja '{}': {}", first_sheet, e))?;

    let mut records = Vec::new();
    let mut header_indices: Option<(usize, usize, usize, usize, usize)> = None;

    for (row_idx, row) in range.rows().enumerate() {
        if row_idx == 0 {
            // Detección dinámica de índices de columnas por nombre
            let mut deal_idx = None;
            let mut client_idx = None;
            let mut company_idx = None;
            let mut policy_idx = None;
            let mut vin_idx = None;

            for (col_idx, cell) in row.iter().enumerate() {
                let text = cell_to_string(cell).to_lowercase();
                if text.contains("deal") || text.contains("acct") || text.contains("cuenta") {
                    deal_idx = Some(col_idx);
                } else if text.contains("client") || text.contains("nombre") || text.contains("buyer") {
                    client_idx = Some(col_idx);
                } else if text.contains("seguro") || text.contains("company") || text.contains("aseguradora") {
                    company_idx = Some(col_idx);
                } else if text.contains("policy") || text.contains("póliza") || text.contains("poliza") {
                    policy_idx = Some(col_idx);
                } else if text.contains("vin") {
                    vin_idx = Some(col_idx);
                }
            }

            let d_i = deal_idx.unwrap_or(0);
            let c_i = client_idx.unwrap_or(1);
            let comp_i = company_idx.unwrap_or(2);
            let pol_i = policy_idx.unwrap_or(3);
            let v_i = vin_idx.unwrap_or(4);
            header_indices = Some((d_i, c_i, comp_i, pol_i, v_i));
            continue;
        }

        let (d_i, c_i, comp_i, pol_i, v_i) = header_indices.unwrap_or((0, 1, 2, 3, 4));

        let deal_raw = row.get(d_i).map(cell_to_string).unwrap_or_default();
        let deal_clean: String = deal_raw.chars().filter(|c| c.is_alphanumeric()).collect();
        if deal_clean.is_empty() {
            continue;
        }

        let client_name = row.get(c_i).map(cell_to_string).unwrap_or_default();
        let insurance_company = row.get(comp_i).map(cell_to_string).unwrap_or_default();
        let policy_no = row.get(pol_i).map(cell_to_string).unwrap_or_default();
        let vin_raw = row.get(v_i).map(cell_to_string).unwrap_or_default();
        let vin: String = vin_raw.chars().filter(|c| c.is_alphanumeric()).collect();

        records.push(InsuranceRecord {
            deal_id: deal_clean,
            client_name,
            insurance_company,
            policy_no,
            vin,
        });
    }

    if records.is_empty() {
        return Err("No se encontraron registros de pólizas válidos en el archivo Excel.".to_string());
    }

    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_real_libro1_excel_if_present() {
        let path = "d:/Programacion/recursos/Recursos BHPH/seguros/Libro1.xlsx";
        if let Ok(bytes) = std::fs::read(path) {
            let res = parse_insurance_excel(&bytes);
            assert!(res.is_ok(), "Fallo al parsear Libro1.xlsx: {:?}", res.err());
            let records = res.unwrap();
            assert_eq!(records.len(), 89, "Se esperaban 89 registros de seguros");

            // Validar primer registro: Fallon Panton
            let r0 = &records[0];
            assert_eq!(r0.deal_id, "174");
            assert!(r0.client_name.contains("Fallon"));
            assert!(r0.insurance_company.contains("United"));
            assert_eq!(r0.vin, "1G1ZB5ST9PF249094");
        }
    }
}
