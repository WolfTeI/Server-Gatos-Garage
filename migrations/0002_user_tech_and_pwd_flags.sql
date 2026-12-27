-- ============================================================================
-- Migración 0002: Flags de Técnico (is_tech) y cambio obligatorio de clave
-- ============================================================================

ALTER TABLE users
    ADD COLUMN IF NOT EXISTS is_tech BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN IF NOT EXISTS must_change_password BOOLEAN NOT NULL DEFAULT FALSE;

-- El usuario administrador técnico inicial (`wolftei`) conserva acceso total
-- a la gestión de usuarios y configuración avanzada.
UPDATE users
SET is_tech = TRUE
WHERE username = 'wolftei' AND role = 'admin';
