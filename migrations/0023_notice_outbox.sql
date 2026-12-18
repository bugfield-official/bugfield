-- Notices for everyone online (game::notice): operator tools queue one; the server takes it
-- (taken = when), sends it to the players online then and keeps the row as the history of what
-- was sent (sent_to = how many players got it; 0 for one too old when taken).
CREATE TABLE notice_outbox (
    id INTEGER PRIMARY KEY,
    text TEXT NOT NULL,
    queued INTEGER NOT NULL,
    taken INTEGER,
    sent_to INTEGER
);
