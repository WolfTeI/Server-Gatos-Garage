# Server Gatos Garage — Backend Cloud Unificado (v2.0.0)
**Desarrollado por WolfTeI** (`wolftei.com.ar` · `info@wolftei.com.ar`)  
*Infraestructura central para Gato's Garage LLC / Ferni's Garage*

---

## Descripción
API REST de alto rendimiento escrita en **Rust (`axum` + `tokio` + `sqlx`)** con motor **PostgreSQL 16**, diseñada como núcleo único del ecosistema empresarial:
- **Identidad y Seguridad Transversal:** Autenticación con **Argon2id** (CSPRNG), sesiones **JWT** y control de acceso por roles (**RBAC**: `admin`, `operator`, `accountant`) + bitácora de auditoría (`security_audit_logs`).
- **Módulo BHPH (`/api/v1/bhph/*`):** Cartera de contratos, conciliación bancaria Chase, cascada de pagos, motor configurable de 5 etapas de Notices y paquetes Bulk / Buy-Back.
- **Módulo Migración (`/api/v1/admin/migration/*`):** Importación atómica del paquete `.zip` exportado desde BHPH v1.3.0 (`bhph.db` + `receipts/`).
- **Módulo Garage (`/api/v1/garage/*`):** Namespace preparado para los módulos de Taller e Inventario sobre la misma base y usuarios.

---

## Despliegue Rápido en VPS Linux

```bash
# 1. Clonar repositorio
git clone https://github.com/WolfTeI/Server-Gatos-Garage.git
cd Server-Gatos-Garage

# 2. Configurar variables de entorno seguras (NUNCA subir .env a Git)
cp .env.example .env
# Editar .env con DATABASE_URL, JWT_SECRET (`openssl rand -hex 32`) y CORS_ALLOWED_ORIGINS

# 3. Levantar PostgreSQL 16 (y opcionalmente el servidor completo vía Docker Compose)
docker compose up -d

# 4. Ejecutar servidor (aplica migraciones automáticamente al iniciar)
cargo run --release
```

Verificación de salud:
```bash
curl http://127.0.0.1:8080/api/v1/health
```

Documentación de ciberseguridad (OWASP Top 10 & ISO 27001/27032): ver `SECURITY_REPORT.md`.
