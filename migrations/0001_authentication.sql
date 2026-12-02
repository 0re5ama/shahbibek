CREATE TABLE auth_credential (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    password_hash text NOT NULL,
    verifier_tag bytea NOT NULL CHECK (octet_length(verifier_tag) = 32),
    sequence_length smallint NOT NULL CHECK (sequence_length BETWEEN 12 AND 30)
);

CREATE TABLE auth_attempt (
    browser_id bytea PRIMARY KEY CHECK (octet_length(browser_id) = 32),
    generation bytea NOT NULL CHECK (octet_length(generation) = 32),
    accepted smallint NOT NULL DEFAULT 0 CHECK (accepted BETWEEN 0 AND 30),
    outcome text NOT NULL DEFAULT 'pending' CHECK (outcome IN ('pending', 'authenticated', 'rejected')),
    expires_at timestamptz NOT NULL
);
CREATE INDEX auth_attempt_expiration ON auth_attempt (expires_at);

CREATE TABLE auth_session (
    token_digest bytea PRIMARY KEY CHECK (octet_length(token_digest) = 32),
    expires_at timestamptz NOT NULL
);
CREATE INDEX auth_session_expiration ON auth_session (expires_at);
