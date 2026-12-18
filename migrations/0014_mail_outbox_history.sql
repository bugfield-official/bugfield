-- Queued mail is kept once delivered (the history of what was sent): delivered is when the
-- server took it (unix seconds), NULL while waiting.
ALTER TABLE mail_outbox ADD COLUMN delivered INTEGER;
