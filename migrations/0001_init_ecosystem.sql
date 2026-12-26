-- ============================================================================
-- Migración Inicial 0001 — Ecosistema Server Gatos Garage (PostgreSQL 16+)
-- Incluye:
--   1. Núcleo transversal de Identidad, Roles (RBAC) y Auditoría (ISO 27001 8.15)
--   2. Módulo completo BHPH Collections Manager (10 tablas operativas)
-- ============================================================================

-- 1. IDENTIDAD Y CONTROL DE ACCESO BASADO EN ROLES (RBAC - OWASP A01 / A07)
CREATE TABLE IF NOT EXISTS users (
    id UUID PRIMARY KEY,
    username TEXT NOT NULL UNIQUE,
    full_name TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    -- Roles: 'admin' (Dirección), 'operator' (Administración/Cobranzas), 'accountant' (Contabilidad solo lectura/reportes)
    role TEXT NOT NULL CHECK (role IN ('admin', 'operator', 'accountant')),
    is_active BOOLEAN NOT NULL DEFAULT TRUE,
    last_login_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- Registro de eventos críticos de seguridad sin PII sensible (ISO 27001 Control 8.15)
CREATE TABLE IF NOT EXISTS security_audit_logs (
    id BIGSERIAL PRIMARY KEY,
    user_id UUID REFERENCES users(id) ON DELETE SET NULL,
    event_type TEXT NOT NULL,
    module TEXT NOT NULL,
    target_id TEXT,
    ip_address TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_audit_created_at ON security_audit_logs(created_at DESC);

-- ============================================================================
-- 2. MÓDULO BHPH COLLECTIONS MANAGER
-- ============================================================================

CREATE TABLE IF NOT EXISTS deals (
    deal_id TEXT PRIMARY KEY,
    buyer_name TEXT NOT NULL,
    phone TEXT,
    email TEXT,
    vehicle_desc TEXT NOT NULL,
    stock_no TEXT,
    vin TEXT,
    deal_date TEXT NOT NULL,
    principal_balance DOUBLE PRECISION NOT NULL DEFAULT 0.0,
    interest_balance DOUBLE PRECISION NOT NULL DEFAULT 0.0,
    total_balance DOUBLE PRECISION NOT NULL DEFAULT 0.0,
    contracted_payment DOUBLE PRECISION NOT NULL DEFAULT 0.0,
    due_amount DOUBLE PRECISION NOT NULL DEFAULT 0.0,
    next_due_date TEXT NOT NULL,
    days_past_due INTEGER NOT NULL DEFAULT 0,
    remaining_payments INTEGER NOT NULL DEFAULT 0,
    down_payment_balance DOUBLE PRECISION NOT NULL DEFAULT 0.0,
    status TEXT NOT NULL DEFAULT 'ACTIVE',
    insurance_company TEXT,
    insurance_policy_no TEXT,
    insurance_due_date TEXT,
    insurance_status TEXT DEFAULT 'Active',
    payment_frequency TEXT DEFAULT 'BIWEEKLY',
    whatsapp_group_url TEXT,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS pup_installments (
    id BIGSERIAL PRIMARY KEY,
    deal_id TEXT NOT NULL REFERENCES deals(deal_id) ON DELETE CASCADE,
    sequence_num INTEGER NOT NULL,
    due_date TEXT NOT NULL,
    amount DOUBLE PRECISION NOT NULL,
    tag_amount DOUBLE PRECISION NOT NULL DEFAULT 0.0,
    description TEXT NOT NULL,
    installment_type TEXT NOT NULL,
    is_paid BOOLEAN NOT NULL DEFAULT FALSE,
    paid_date TEXT
);

CREATE TABLE IF NOT EXISTS bank_transactions (
    id BIGSERIAL PRIMARY KEY,
    posting_date TEXT NOT NULL,
    raw_description TEXT NOT NULL,
    amount DOUBLE PRECISION NOT NULL,
    channel TEXT NOT NULL,
    extracted_payer_name TEXT,
    reference_code TEXT,
    matched_deal_id TEXT,
    match_score INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'Unmatched',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (posting_date, raw_description, amount)
);

CREATE TABLE IF NOT EXISTS payments (
    id BIGSERIAL PRIMARY KEY,
    deal_id TEXT NOT NULL REFERENCES deals(deal_id) ON DELETE CASCADE,
    bank_transaction_id BIGINT,
    payment_date TEXT NOT NULL,
    amount DOUBLE PRECISION NOT NULL,
    payment_method TEXT NOT NULL,
    reference TEXT NOT NULL,
    payer_name TEXT NOT NULL,
    receipt_issued BOOLEAN NOT NULL DEFAULT FALSE,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS payer_aliases (
    id BIGSERIAL PRIMARY KEY,
    deal_id TEXT NOT NULL REFERENCES deals(deal_id) ON DELETE CASCADE,
    alias_name TEXT NOT NULL,
    notes TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (deal_id, alias_name)
);

CREATE TABLE IF NOT EXISTS arrangements (
    id BIGSERIAL PRIMARY KEY,
    deal_id TEXT NOT NULL REFERENCES deals(deal_id) ON DELETE CASCADE,
    status TEXT NOT NULL,
    note TEXT NOT NULL,
    promise_date TEXT,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS payment_notices (
    id BIGSERIAL PRIMARY KEY,
    deal_id TEXT NOT NULL REFERENCES deals(deal_id) ON DELETE CASCADE,
    amount DOUBLE PRECISION NOT NULL,
    channel TEXT NOT NULL,
    payer_name TEXT,
    reference_note TEXT,
    notice_date TEXT NOT NULL,
    image_data TEXT,
    status TEXT NOT NULL DEFAULT 'InTransit',
    matched_bank_tx_id BIGINT,
    payment_id BIGINT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS bulk_packages (
    id BIGSERIAL PRIMARY KEY,
    name TEXT NOT NULL,
    agency_name TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'Active',
    notes TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS bulk_deal_assignments (
    id BIGSERIAL PRIMARY KEY,
    package_id BIGINT NOT NULL REFERENCES bulk_packages(id) ON DELETE CASCADE,
    deal_id TEXT NOT NULL REFERENCES deals(deal_id) ON DELETE CASCADE,
    original_debt DOUBLE PRECISION NOT NULL,
    agreed_amount DOUBLE PRECISION NOT NULL,
    agreed_percentage DOUBLE PRECISION NOT NULL,
    status TEXT NOT NULL DEFAULT 'Active',
    assigned_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    reverted_at TIMESTAMPTZ,
    refund_amount DOUBLE PRECISION,
    notes TEXT
);

CREATE TABLE IF NOT EXISTS notice_settings (
    key TEXT PRIMARY KEY,
    value JSONB NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- Cuenta contable reservada para imputación de ventas externas en splits
INSERT INTO deals (
    deal_id, buyer_name, status, deal_date, next_due_date,
    contracted_payment, total_balance, principal_balance, due_amount,
    days_past_due, remaining_payments, vehicle_desc
) VALUES (
    'SALES', 'VENTAS EXTERNAS / SALES (FINANCIERAS)', 'ACTIVE', '2026-01-01', '2099-12-31',
    0.0, 0.0, 0.0, 0.0, 0, 0, 'CUENTA CONTABLE DE VENTAS'
) ON CONFLICT (deal_id) DO NOTHING;

-- Índices operativos
CREATE INDEX IF NOT EXISTS idx_deals_status ON deals(status);
CREATE INDEX IF NOT EXISTS idx_deals_days_past_due ON deals(days_past_due);
CREATE INDEX IF NOT EXISTS idx_pup_deal_id ON pup_installments(deal_id);
CREATE INDEX IF NOT EXISTS idx_bank_trans_status ON bank_transactions(status);
CREATE INDEX IF NOT EXISTS idx_payments_deal_id ON payments(deal_id);
CREATE INDEX IF NOT EXISTS idx_aliases_name ON payer_aliases(alias_name);
CREATE INDEX IF NOT EXISTS idx_notices_status ON payment_notices(status);
CREATE INDEX IF NOT EXISTS idx_notices_deal_id ON payment_notices(deal_id);
CREATE INDEX IF NOT EXISTS idx_bulk_assignments_pkg ON bulk_deal_assignments(package_id);
CREATE INDEX IF NOT EXISTS idx_bulk_assignments_deal ON bulk_deal_assignments(deal_id);
