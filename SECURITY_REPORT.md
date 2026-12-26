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
| **`zip` + `rusqlite` (solo lectura)** | Importador de paquetes `.zip` desde BHPH v1.3.0. | Validación anti-*Zip Slip* (`is_safe_flat_filename`) y limpieza automática de temporales mediante guardia RAII (`Drop`). |

---

## 2. Mapa de Endpoints y Control de Acceso (RBAC — OWASP A01)

| Ruta HTTP | Nivel de Seguridad / Rol | Mecanismo de Manejo |
| :--- | :--- | :--- |
| `GET /api/v1/health` | Público (monitoreo VPS) | Solo retorna nombre del servicio y versión, sin detalles de infraestructura interna. |
| `POST /api/v1/auth/bootstrap` | Público **una única vez** (`COUNT(users) == 0`) | Bloquea automáticamente con `403 Forbidden` ni bien existe el primer administrador. |
| `POST /api/v1/auth/login` | Público | Verifica Argon2id en tiempo constante, emite JWT de corta duración y registra evento en `security_audit_logs` sin PII. |
| `GET /api/v1/auth/me` | Autenticado (cualquier rol activo) | Extractor `AuthUser` valida firma, expiración del JWT y vigencia del usuario en DB. |
| `GET /api/v1/bhph/deals` | Autenticado (`admin`, `operator`, `accountant`) | Extractor `AuthUser` + consulta parametrizada en PostgreSQL. |
| `GET /api/v1/bhph/notice-config` | Autenticado (`admin`, `operator`, `accountant`) | Lectura JSONB con fallback *fail-safe* a valores operativos por defecto. |
| `PUT /api/v1/bhph/notice-config` | Escritura (`admin`, `operator`) | Valida `role.can_write_operations()` (`403` a `accountant`) + invariantes numéricas estrictas. |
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
