-- Keep migration 0001 and its tables intact for executable rollback.
CREATE TABLE auth_totp_credential (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    encrypted_seed bytea NOT NULL CHECK (octet_length(encrypted_seed) = 60),
    last_used_step bigint NOT NULL CHECK (last_used_step >= 0)
);

CREATE TABLE auth_totp_attempt (
    browser_id bytea PRIMARY KEY CHECK (octet_length(browser_id) = 32),
    failures smallint NOT NULL DEFAULT 0 CHECK (failures BETWEEN 0 AND 5),
    expires_at timestamptz NOT NULL
);
CREATE INDEX auth_totp_attempt_expiration ON auth_totp_attempt (expires_at);

-- Preserve active browser lockouts. Partial legacy attempts cannot be converted.
INSERT INTO auth_totp_attempt (browser_id, failures, expires_at)
SELECT browser_id, 5, expires_at FROM auth_attempt
WHERE outcome = 'rejected' AND expires_at > clock_timestamp();

-- A legacy session cannot authorize requests after the TOTP cutover.
CREATE TABLE auth_totp_session (
    token_digest bytea PRIMARY KEY CHECK (octet_length(token_digest) = 32),
    expires_at timestamptz NOT NULL
);
CREATE INDEX auth_totp_session_expiration ON auth_totp_session (expires_at);
