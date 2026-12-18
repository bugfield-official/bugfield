-- Notices on the game's login screen and in the launcher's news (dispatch get_notice_list).
-- Operator tools write them; the dispatch answers those running, each in the language asked.
CREATE TABLE board_notices (
    id INTEGER PRIMARY KEY,
    sort INTEGER NOT NULL DEFAULT 0,       -- the game's orderId: lower comes first
    start_time INTEGER NOT NULL,           -- shown from (unix seconds) ...
    end_time INTEGER NOT NULL,             -- ... until
    popup INTEGER NOT NULL DEFAULT 0,      -- 1: opens by itself before login
    updated INTEGER NOT NULL);             -- last written (unix seconds)
CREATE TABLE board_notice_texts (
    notice_id INTEGER NOT NULL REFERENCES board_notices(id) ON DELETE CASCADE,
    language INTEGER NOT NULL,             -- the game's number: 1 English, 2 Traditional
                                           -- Chinese, 3 Japanese, 4 Korean
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    picture TEXT,                          -- a file in <var>/notices/, above the text
    picture_height INTEGER,                -- its height in pixels
    PRIMARY KEY (notice_id, language));
