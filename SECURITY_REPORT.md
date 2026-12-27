# Informe de Seguridad y Arquitectura (SECURITY_REPORT.md)
## Server Gatos Garage v2.0.0 — Ecosistema Cloud Unificado (WolfTeI)

## 1. Auditoría de Stack y Dependencias

| Tecnología / Crate | Propósito en el Sistema | Contribución a la Seguridad |
| :--- | :--- | :--- |
| **Rust 2021 + `axum` 0.8 + `tokio`** | Servidor HTTP/REST asíncrono compilado a binario nativo. | Seguridad de memoria en tiempo de compilación (previene buffer overflows, data races y use-after-free). |
| **`sqlx` 0.8 + PostgreSQL 16** | Acceso asíncrono a base de datos relacional empresarial con TLS (`rustls`). | Consultas 100% parametrizadas (`$1, $2...`) y transacciones ACID concurrentes (elimina SQL Injection — OWASP A03). |
| **`argon2` 0.5 + `rand` (`OsRng`)** | Hashing de credenciales de usuarios. | Algoritmo ganador de PHC (`Argon2id`) con salt criptográfico CSPRNG por usuario (OWASP A07). |
| **`jsonwebtoken` 9** | Tokens de acceso firmados de corta duración. | Sesiones sin estado firmadas con secreto CSPRNG >= 32 bytes desde `.env`, incluyendo rol RBAC (`admin`, `operator`, `accountant`). |
| **`tower-http` (`cors`, `limit`, `trace`)** | Middlewares de frontera HTTP. | Lista blanca estricta de orígenes CORS (`CORS_ALLOWED_ORIGINS`), límite de tamaño de body para prevenir DoS y trazabilidad estructurada. |
| **`dotenvy`** | Gestión de configuración por entorno. | Cero secretos hardcodeados en código fuente (`.env` excluido en `.gitignore` — Secret Management). |
| **`zip` (=2.4.2) + `rusqlite` (solo lectura)** | Importador de paquetes `.zip` desde BHPH v1.3.0. | Validación anti-*Zip Slip* (`is_safe_flat_filename`) y limpieza automática de temporales mediante guardia RAII (`Drop`). Fijado en `2.4.2` por compatibilidad con `calamine 0.26`. |
| **`calamine` + `csv` + `pdf-extract` (vendorizado) + `lopdf` + `regex` + `unicode-normalization`** | Parsers de extractos Chase (CSV/PDF), DealerCenter y pólizas de seguro. | Procesamiento en memoria con tipos estrictos y sin ejecución de comandos externos; `pdf-extract` parcheado localmente en `vendor/` para estabilidad ante PDFs malformados. |

---

## 2. Mapa de Endpoints y Control de Acceso (RBAC — OWASP A01)

| Ruta HTTP | Nivel de Seguridad / Rol | Mecanismo de Manejo |
| :--- | :--- | :--- |
| `GET /api/v1/health` | Público (monitoreo VPS) | Solo retorna nombre del servicio y versión, sin detalles de infraestructura interna. |
| `GET /api/v1/auth/status` | Público | Indica si el sistema ya completó el bootstrap inicial (sin exponer usuarios). |
| `POST /api/v1/auth/bootstrap` | Público **una única vez** (`COUNT(users) == 0`) | Bloquea automáticamente con `403 Forbidden` ni bien existe el primer administrador. |
| `POST /api/v1/auth/login` | Público | Verifica Argon2id en tiempo constante, emite JWT de corta duración y registra evento en `security_audit_logs` sin PII. |
| `GET /api/v1/auth/me` | Autenticado (cualquier rol activo) | Extractor `AuthUser` valida firma, expiración del JWT y vigencia del usuario en DB. |
| `POST /api/v1/auth/change-password` | Autenticado | Valida contraseña actual y re-hashea con Argon2id. |
| `GET/POST/PATCH/DELETE /api/v1/auth/users` | Exclusivo `admin` + `is_tech` | Gestión RBAC de usuarios (`admin`, `operator`, `accountant`); valida `require_tech_admin()` y marca `must_change_password = TRUE` en altas/reseteos. |
| `GET /api/v1/bhph/deals` (+ detalle, métricas) | Autenticado (`admin`, `operator`, `accountant`) | Extractor `AuthUser` + consulta parametrizada en PostgreSQL (enriquecimiento sin N+1). |
| `POST /api/v1/bhph/deals/*` (import, audit, calibrate, pup, arrangements, insurance) | Escritura (`admin`, `operator`) | Valida `require_write()` (`403` a `accountant`) + transacciones ACID. |
| `POST /api/v1/bhph/lifecycle/*` (repo, paid-off, charged-off, cancelled, reactivate) | Escritura (`admin`, `operator`) | Valida `require_write()` + registro de eventos de ciclo de vida. |
| `GET /api/v1/bhph/notice-config` | Autenticado (`admin`, `operator`, `accountant`) | Lectura JSONB con fallback *fail-safe* a valores operativos por defecto. |
| `PUT /api/v1/bhph/notice-config` (+ reset) | Escritura (`admin`, `operator`) | Valida `require_write()` + invariantes numéricas estrictas. |
| `POST/GET /api/v1/bhph/payments/*` (apply waterfall/PUP/ACH, revert, receipt A5, payment-notices) | Lectura autenticada / Escritura (`admin`, `operator`) | Transacciones ACID, validación de montos y almacenamiento seguro de recibos. |
| `GET/POST /api/v1/bhph/reconciliation/*` (Chase CSV/PDF, confirm, split, revert, ignore, aliases, ACH returns) | Lectura autenticada / Escritura (`admin`, `operator`) | Parsers en memoria + validación RBAC en toda mutación. |
| `GET/POST /api/v1/bhph/financial/*` & `/api/v1/bhph/bulk/*` (revenue-history, monthly-report, packages, assign, revert) | Lectura autenticada / Escritura (`admin`, `operator`) | Consultas parametrizadas + control de rol antes de revertir o asignar paquetes. |
| `GET /api/v1/garage/status` | Autenticado | Namespace reservado para los futuros módulos de Taller e Inventario de Gato's Garage. |
| `POST /api/v1/admin/migration/import-bhph-zip` | Exclusivo `admin` | Valida `role.is_admin()`, límite `DefaultBodyLimit` 100 MB, filtro anti-*Zip Slip* y transacción ACID en PostgreSQL. |

---

## 3. Estrategia de Sanitización

1. **Prevención de SQL Injection (OWASP A03):** Prohibida la concatenación de strings SQL; el 100% de las consultas utiliza placeholders posicionales tipados (`$1`, `$2`) en `sqlx`.
2. **Prevención de XSS y Template Injection:** La API consume y responde estrictamente `application/json`; las plantillas de Notices se almacenan como texto plano con marcadores `{{clave}}` sin evaluación de código ni HTML.
3. **Manejo de Errores y Logs (ISO 27001 8.15 & ISO 27032):** `ApiError` envía los errores técnicos únicamente al logger interno (`tracing::error!`) sin contraseñas ni PII, devolviendo al cliente mensajes genéricos controlados.

---

## 4. Matriz de Prevención de Vulnerabilidades

| Vulnerabilidad / Vector | Ataque Prevenido (OWASP Top 10 / ISO) | Medida Implementada |
| :--- | :--- | :--- |
| Escalada de privilegios desde perfil contable | **OWASP A01 — Broken Access Control** | Extractor `AuthUser` + validación explícita de `UserRole` (`admin`, `operator`, `accountant`) en cada endpoint de escritura. |
| Exposición de llaves o credenciales en repositorio | **OWASP A02 / Secret Management** | `AppConfig::from_env()` aborta el arranque si `JWT_SECRET` (< 32 chars) o `DATABASE_URL` no están definidos en `.env`. |
| Inyección SQL en filtros o migración | **OWASP A03 — Injection** | Binding estricto con `sqlx::query` / `query_as` y tipos nativos de PostgreSQL. |
| Escritura arbitraria al descomprimir `.zip` | **OWASP A01 / A04 — Zip Slip** | `is_safe_flat_filename` descarta cualquier entrada con `/`, `\` o `..` fuera de `receipts/`. |
| Robo de hashes de contraseñas | **OWASP A07 — Identification & Auth Failures** | Hashing `Argon2id` con salt CSPRNG único por usuario. |
| Fuga de detalles de infraestructura en errores | **ISO/IEC 27032 — Resiliencia** | Separación estricta entre `tracing` interno y respuesta JSON genérica en `ApiError`. |
