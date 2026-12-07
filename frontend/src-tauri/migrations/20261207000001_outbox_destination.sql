-- Fingerprint of the destination URL at enqueue time; worker refuses to send if it changed.
ALTER TABLE webhook_outbox ADD COLUMN destination_hash TEXT;
