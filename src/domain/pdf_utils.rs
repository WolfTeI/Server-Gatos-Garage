use std::panic;

/// Extrae texto de un archivo PDF en memoria de manera resiliente y segura.
/// Soporta documentos con diversas codificaciones de fuentes (como SymbolEncoding en extractos de Chase),
/// ejecutándose bajo catch_unwind para prevenir cierres abruptos de la aplicación.
pub fn extract_text_safely(bytes: &[u8]) -> Result<String, String> {
    if bytes.is_empty() {
        return Err("El archivo PDF recibido está vacío (0 bytes).".to_string());
    }

    // 1. Intentar con el motor nativo pdf-extract (parcheado contra SymbolEncoding y fuentes especiales)
    let pdf_extract_result = panic::catch_unwind(|| {
        pdf_extract::extract_text_from_mem(bytes)
    });

    if let Ok(Ok(text)) = &pdf_extract_result {
        if !text.trim().is_empty() {
            return Ok(text.clone());
        }
    }

    // 2. Fallback a lopdf página por página con tolerancia a errores de codificación
    let lopdf_result = panic::catch_unwind(|| -> Result<String, String> {
        let doc = lopdf::Document::load_mem(bytes)
            .map_err(|e| format!("Error cargando estructura del PDF: {}", e))?;

        let pages = doc.get_pages();
        if pages.is_empty() {
            return Err("El documento PDF no contiene páginas legibles.".to_string());
        }

        let mut page_numbers: Vec<u32> = pages.keys().copied().collect();
        page_numbers.sort_unstable();

        let mut full_text = String::new();
        let mut extracted_any = false;

        for &page_num in &page_numbers {
            if let Ok(page_text) = doc.extract_text(&[page_num]) {
                if !page_text.trim().is_empty() {
                    full_text.push_str(&page_text);
                    full_text.push('\n');
                    extracted_any = true;
                }
            }
        }

        if extracted_any {
            Ok(full_text)
        } else {
            Err("No se pudo extraer texto legible del PDF.".to_string())
        }
    });

    if let Ok(Ok(text)) = lopdf_result {
        if !text.trim().is_empty() {
            return Ok(text);
        }
    }

    match pdf_extract_result {
        Ok(Err(e)) => Err(format!("Error al extraer texto del PDF: {}", e)),
        _ => Err("El archivo PDF no pudo ser procesado por el motor nativo (archivo protegido con contraseña o formato no compatible).".to_string()),
    }
}
