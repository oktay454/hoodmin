BEGIN;
ALTER TABLE accounts ADD COLUMN auth_version uuid NOT NULL DEFAULT gen_random_uuid();
-- Like accounts and web_sessions, these belong to the global identity layer.
-- HTTP handlers always derive account_id from the authenticated human session.
CREATE TABLE account_security (
	account_id uuid PRIMARY KEY REFERENCES accounts(id),
	totp_secret bytea,
	pending_secret bytea,
	pending_binding bytea,
	pending_until timestamptz,
	last_step bigint,
	recovery_hashes jsonb NOT NULL DEFAULT '[]' CHECK(jsonb_typeof(recovery_hashes)='array')
);
CREATE TABLE account_passkeys (
	id uuid PRIMARY KEY,
	account_id uuid NOT NULL REFERENCES accounts(id),
	name text NOT NULL CHECK(length(name) BETWEEN 1 AND 120),
	credential_id bytea UNIQUE NOT NULL,
	credential jsonb NOT NULL,
	created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX passkeys_account ON account_passkeys(account_id);
CREATE TABLE auth_challenges (
	id uuid PRIMARY KEY,
	account_id uuid NOT NULL REFERENCES accounts(id),
	kind text NOT NULL CHECK(kind IN ('registration','authentication')),
	binding bytea NOT NULL,
	state jsonb NOT NULL,
	auth_version uuid NOT NULL,
	expires_at timestamptz NOT NULL DEFAULT now()+interval '5 minutes'
);
CREATE INDEX auth_challenges_account ON auth_challenges(account_id);
COMMIT;
