//! Notices on the game's login screen and in the launcher's news (migration 31; the
//! dispatch's get_notice_list). Operator tools write them; the server only reads.

use rusqlite::params;

use super::{Db, Result};

/// The game's language number for English. A notice with no text in the language asked is
/// shown in English; one with neither is not shown.
pub const ENGLISH: i64 = 1;

/// One language's text of a notice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardText {
    /// The game's number: 1 English, 2 Traditional Chinese, 3 Japanese, 4 Korean.
    pub language: i64,
    pub title: String,
    pub body: String,
    /// A file in `<var>/notices/` and its height in pixels, shown above the text.
    pub picture: Option<(String, i64)>,
}

/// A notice and its texts, as tools write it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewBoardNotice {
    /// Lower comes first (the game's orderId).
    pub sort: i64,
    /// Shown from `start` until `end` (unix seconds).
    pub start: i64,
    pub end: i64,
    /// Opens by itself before login.
    pub popup: bool,
    /// Last written (unix seconds).
    pub updated: i64,
    pub texts: Vec<BoardText>,
}

/// A running notice in the language it is shown in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardNotice {
    pub id: i64,
    pub sort: i64,
    pub start: i64,
    pub end: i64,
    pub popup: bool,
    pub updated: i64,
    pub text: BoardText,
}

impl Db {
    /// Writes a notice with its texts and returns its id. Call inside a transaction.
    pub fn add_board_notice(&self, notice: &NewBoardNotice) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO board_notices (sort, start_time, end_time, popup, updated)
             VALUES (?, ?, ?, ?, ?)",
            params![
                notice.sort,
                notice.start,
                notice.end,
                notice.popup,
                notice.updated
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        let mut text = self.conn.prepare_cached(
            "INSERT INTO board_notice_texts
             (notice_id, language, title, body, picture, picture_height)
             VALUES (?, ?, ?, ?, ?, ?)",
        )?;
        for t in &notice.texts {
            let (picture, height) = t.picture.clone().unzip();
            text.execute(params![id, t.language, t.title, t.body, picture, height])?;
        }
        Ok(id)
    }

    /// The notices running at `now` (start <= now < end), by sort then id, each in `language`
    /// or else English.
    pub fn board_notices(&self, language: i64, now: i64) -> Result<Vec<BoardNotice>> {
        let mut q = self.conn.prepare_cached(
            "SELECT n.id, n.sort, n.start_time, n.end_time, n.popup, n.updated,
                    t.language, t.title, t.body, t.picture, t.picture_height
             FROM board_notices n
             JOIN board_notice_texts t ON t.notice_id = n.id AND t.language =
                  CASE WHEN EXISTS (SELECT 1 FROM board_notice_texts x
                                    WHERE x.notice_id = n.id AND x.language = ?1)
                       THEN ?1 ELSE ?2 END
             WHERE n.start_time <= ?3 AND ?3 < n.end_time
             ORDER BY n.sort, n.id",
        )?;
        q.query_map(params![language, ENGLISH, now], |r| {
            let picture: Option<String> = r.get(9)?;
            let height: Option<i64> = r.get(10)?;
            Ok(BoardNotice {
                id: r.get(0)?,
                sort: r.get(1)?,
                start: r.get(2)?,
                end: r.get(3)?,
                popup: r.get(4)?,
                updated: r.get(5)?,
                text: BoardText {
                    language: r.get(6)?,
                    title: r.get(7)?,
                    body: r.get(8)?,
                    picture: picture.zip(height),
                },
            })
        })?
        .collect()
    }
}
