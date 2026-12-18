-- Mail from operator tools may be one of the game's mail templates (Mail.json id): the client
-- then shows the template's own title, sender and text, `content` filling its {0} blanks; NULL:
-- a plain mail with the row's title, sender and content.
ALTER TABLE mail_outbox ADD COLUMN model_id INTEGER;
