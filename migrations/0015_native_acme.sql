BEGIN;
-- Account credentials, pending order/key and cached chain share the tenant vault.
ALTER TABLE acme_orders ADD COLUMN native_state bytea;
COMMIT;
