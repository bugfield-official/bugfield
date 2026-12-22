//! The Photo Wall's photos with their likes, favourites and reports (game/photos).

use rusqlite::{OptionalExtension, Row, params};

use super::{Db, Result};

/// Codes start here and count the seconds from the start of 2026, so that a database put back from
/// a copy gives none that was given after it.
const FIRST_CODE: i64 = 10_000_000;
const START_OF_2026: i64 = 1_767_225_600;

/// A photo about to be put up.
#[derive(Debug, Clone)]
pub struct NewPhoto {
    pub player_id: u32,
    /// Unix seconds, and the game day it counts for.
    pub uploaded: i64,
    pub day: i64,
    pub title: String,
    pub tags: [String; 3],
    /// protocol PhotoDetailInfo
    pub shown: Vec<u8>,
    /// The size of its files.
    pub bytes: u64,
}

/// How much there may be on the wall.
#[derive(Debug, Clone, Copy)]
pub struct WallLimits {
    /// Photos up at once and uploads a day, a player.
    pub held: u32,
    pub daily: u32,
    /// All photos' files together.
    pub bytes: u64,
}

/// Why a player reports a photo.
#[derive(Debug, Clone)]
pub struct PhotoReport {
    /// Unix seconds
    pub at: i64,
    /// The reason picked from the game's list (protocol ReportStatus).
    pub kind: i32,
    /// What they wrote.
    pub reason: String,
}

/// What came of putting a photo up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Added {
    Code(i64),
    /// The player has as many as they may.
    Full,
    /// The player uploaded as many today as they may.
    DayFull,
    /// An operator keeps the player from uploading.
    Banned,
    /// The wall has as many bytes as it may.
    WallFull,
}

/// A photo as one player sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Photo {
    pub code: i64,
    pub player_id: u32,
    pub uploaded: i64,
    pub title: String,
    pub tags: [String; 3],
    pub shown: Vec<u8>,
    pub dye_copies: u32,
    pub likes: u32,
    pub favorites: u32,
    /// By the player who looks.
    pub liked: bool,
    pub favorite: bool,
}

/// Which photos a list shows, and in which order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhotoList {
    /// Liked on this game day: most of its likes first, of equal ones the older.
    LikedOn(i64),
    /// Any, in no order.
    Any,
    Newest,
    /// A player's own, newest first.
    By(u32),
    /// A player's favourites, the last added first.
    FavoritesOf(u32),
    /// Title or tag with this text, newest first.
    Text(String),
    Code(i64),
    /// By the player with this UID, newest first.
    Uid(u32),
}

const COLUMNS: &str = "code, player_id, uploaded, title, tag1, tag2, tag3, shown, dye_copies, \
    (SELECT COUNT(*) FROM photo_likes l WHERE l.code=p.code), \
    (SELECT COUNT(*) FROM photo_favorites f WHERE f.code=p.code), \
    EXISTS (SELECT 1 FROM photo_likes l WHERE l.code=p.code AND l.player_id=?2), \
    EXISTS (SELECT 1 FROM photo_favorites f WHERE f.code=p.code AND f.player_id=?2)";

fn photo(r: &Row) -> Result<Photo> {
    Ok(Photo {
        code: r.get(0)?,
        player_id: r.get(1)?,
        uploaded: r.get(2)?,
        title: r.get(3)?,
        tags: [r.get(4)?, r.get(5)?, r.get(6)?],
        shown: r.get(7)?,
        dye_copies: r.get(8)?,
        likes: r.get(9)?,
        favorites: r.get(10)?,
        liked: r.get(11)?,
        favorite: r.get(12)?,
    })
}

impl Db {
    /// Takes a photo in if the player may have one more and the wall has room; it is not up
    /// before `put_up`. Call inside a transaction.
    pub fn add_photo(&self, p: &NewPhoto, limits: WallLimits) -> Result<Added> {
        let one = |sql: &str| {
            self.conn
                .query_row(sql, [p.player_id], |r| r.get::<_, u32>(0))
        };
        if one("SELECT COUNT(*) FROM photo_bans WHERE player_id=?")? > 0 {
            return Ok(Added::Banned);
        }
        if one("SELECT COUNT(*) FROM photos WHERE player_id=?")? >= limits.held {
            return Ok(Added::Full);
        }
        if self.photo_uploads(p.player_id, p.day)? >= limits.daily {
            return Ok(Added::DayFull);
        }
        if self.photo_bytes()? + p.bytes > limits.bytes {
            return Ok(Added::WallFull);
        }
        self.conn.execute(
            "INSERT INTO photo_days (player_id, day, uploads) VALUES (?1,?2,1) \
             ON CONFLICT (player_id) DO UPDATE SET \
             uploads = CASE WHEN day=?2 THEN uploads+1 ELSE 1 END, day=?2",
            params![p.player_id, p.day],
        )?;
        let last: Option<i64> = self
            .conn
            .query_row(
                "SELECT seq FROM sqlite_sequence WHERE name='photos'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let code = (FIRST_CODE + p.uploaded - START_OF_2026).max(last.unwrap_or(0) + 1);
        let [tag1, tag2, tag3] = &p.tags;
        self.conn.execute(
            "INSERT INTO photos (code, player_id, uploaded, title, tag1, tag2, tag3, shown, bytes) \
             VALUES (?,?,?,?,?,?,?,?,?)",
            params![
                code,
                p.player_id,
                p.uploaded,
                p.title,
                tag1,
                tag2,
                tag3,
                p.shown,
                p.bytes as i64
            ],
        )?;
        Ok(Added::Code(code))
    }

    /// Shows a photo to everyone, now that its pictures are kept; the photo as its owner sees it.
    pub fn put_up(&self, code: i64, owner: u32) -> Result<Option<Photo>> {
        self.conn
            .execute("UPDATE photos SET up=1 WHERE code=?", [code])?;
        self.photo(code, owner)
    }

    /// Takes out the photos whose upload the server's end cut short. Before anyone uploads.
    pub fn remove_unfinished_photos(&self) -> Result<usize> {
        self.conn.execute("DELETE FROM photos WHERE up=0", [])
    }

    /// The codes whose pictures are to be removed.
    pub fn photo_trash(&self) -> Result<Vec<i64>> {
        let mut codes = self.conn.prepare_cached("SELECT code FROM photo_trash")?;
        codes.query_map([], |r| r.get(0))?.collect()
    }

    pub fn trash_picture(&self, code: i64) -> Result<()> {
        let add = "INSERT OR IGNORE INTO photo_trash (code) VALUES (?)";
        self.conn.execute(add, [code])?;
        Ok(())
    }

    /// The pictures of this code are removed.
    pub fn trash_emptied(&self, code: i64) -> Result<()> {
        let done = "DELETE FROM photo_trash WHERE code=?";
        self.conn.execute(done, [code])?;
        Ok(())
    }

    /// The size of all photos' files.
    pub fn photo_bytes(&self) -> Result<u64> {
        let sum = "SELECT COALESCE(SUM(bytes), 0) FROM photos";
        self.conn
            .query_row(sum, [], |r| r.get::<_, i64>(0))
            .map(|n| n as u64)
    }

    /// How many photos a player uploaded on this game day.
    pub fn photo_uploads(&self, player_id: u32, day: i64) -> Result<u32> {
        let uploads = self.conn.query_row(
            "SELECT uploads FROM photo_days WHERE player_id=? AND day=?",
            params![player_id, day],
            |r| r.get(0),
        );
        Ok(uploads.optional()?.unwrap_or(0))
    }

    /// Takes a photo down, with its likes, favourites and reports, and has its pictures removed
    /// (`photo_trash`); false when there is none.
    pub fn remove_photo(&self, code: i64) -> Result<bool> {
        let removed = self
            .conn
            .execute("DELETE FROM photos WHERE code=?", [code])?;
        Ok(removed > 0)
    }

    /// A photo as `viewer` sees it.
    pub fn photo(&self, code: i64, viewer: u32) -> Result<Option<Photo>> {
        self.conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM photos p WHERE code=?1 AND up"),
                params![code, viewer],
                photo,
            )
            .optional()
    }

    /// The codes of a list's photos, `most` at most.
    pub fn photo_list(&self, list: &PhotoList, most: u32) -> Result<Vec<i64>> {
        let codes = |sql: &str, of: &dyn rusqlite::ToSql| {
            let mut found = self.conn.prepare_cached(sql)?;
            found
                .query_map(params![of, most], |r| r.get(0))?
                .collect::<Result<Vec<i64>>>()
        };
        match list {
            PhotoList::LikedOn(day) => codes(
                "SELECT code FROM photo_likes WHERE day=?1 GROUP BY code \
                 ORDER BY COUNT(*) DESC, code LIMIT ?2",
                day,
            ),
            PhotoList::Any => codes(
                "SELECT code FROM photos WHERE up AND ?1=0 ORDER BY random() LIMIT ?2",
                &0,
            ),
            PhotoList::Newest => codes(
                "SELECT code FROM photos WHERE up AND ?1=0 ORDER BY code DESC LIMIT ?2",
                &0,
            ),
            PhotoList::By(player) => codes(
                "SELECT code FROM photos WHERE player_id=?1 AND up ORDER BY code DESC LIMIT ?2",
                player,
            ),
            PhotoList::FavoritesOf(player) => codes(
                "SELECT code FROM photo_favorites WHERE player_id=?1 \
                 ORDER BY added DESC, code DESC LIMIT ?2",
                player,
            ),
            PhotoList::Text(text) => codes(
                "SELECT code FROM photos WHERE up AND (instr(lower(title), lower(?1)) \
                 OR instr(lower(tag1), lower(?1)) OR instr(lower(tag2), lower(?1)) \
                 OR instr(lower(tag3), lower(?1))) ORDER BY code DESC LIMIT ?2",
                text,
            ),
            PhotoList::Code(code) => codes(
                "SELECT code FROM photos WHERE code=?1 AND up LIMIT ?2",
                code,
            ),
            PhotoList::Uid(uid) => codes(
                "SELECT code FROM photos JOIN players USING (player_id) WHERE label=?1 AND up \
                 ORDER BY code DESC LIMIT ?2",
                uid,
            ),
        }
    }

    /// Every photo's code, those not up yet too.
    pub fn photo_codes(&self) -> Result<Vec<i64>> {
        let mut codes = self.conn.prepare("SELECT code FROM photos")?;
        codes.query_map([], |r| r.get(0))?.collect()
    }

    /// Notes a like, or takes it back (`on` false); false when it was so already.
    pub fn like_photo(&self, code: i64, player_id: u32, day: i64, on: bool) -> Result<bool> {
        let changed = if on {
            self.conn.execute(
                "INSERT OR IGNORE INTO photo_likes (code, player_id, day) VALUES (?,?,?)",
                params![code, player_id, day],
            )?
        } else {
            self.conn.execute(
                "DELETE FROM photo_likes WHERE code=? AND player_id=?",
                params![code, player_id],
            )?
        };
        Ok(changed > 0)
    }

    /// How many favourites a player has.
    pub fn favorite_photos(&self, player_id: u32) -> Result<u32> {
        self.conn.query_row(
            "SELECT COUNT(*) FROM photo_favorites WHERE player_id=?",
            [player_id],
            |r| r.get(0),
        )
    }

    /// Adds a favourite at `now`, or takes it away (None); false when it was so already.
    pub fn favorite_photo(&self, code: i64, player_id: u32, now: Option<i64>) -> Result<bool> {
        let changed = match now {
            Some(now) => self.conn.execute(
                "INSERT OR IGNORE INTO photo_favorites (player_id, code, added) VALUES (?,?,?)",
                params![player_id, code, now],
            )?,
            None => self.conn.execute(
                "DELETE FROM photo_favorites WHERE player_id=? AND code=?",
                params![player_id, code],
            )?,
        };
        Ok(changed > 0)
    }

    pub fn rename_photo(&self, code: i64, title: &str, tags: [&str; 2]) -> Result<()> {
        self.conn.execute(
            "UPDATE photos SET title=?, tag1=?, tag2=? WHERE code=?",
            params![title, tags[0], tags[1], code],
        )?;
        Ok(())
    }

    /// Someone copied a dye from the photo.
    pub fn count_dye_copy(&self, code: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE photos SET dye_copies=dye_copies+1 WHERE code=?",
            [code],
        )?;
        Ok(())
    }

    /// Notes a report; false when the player reported the photo before.
    pub fn report_photo(&self, code: i64, player_id: u32, report: &PhotoReport) -> Result<bool> {
        let noted = self.conn.execute(
            "INSERT OR IGNORE INTO photo_reports (code, player_id, reported, kind, reason) \
             VALUES (?,?,?,?,?)",
            params![code, player_id, report.at, report.kind, report.reason],
        )?;
        Ok(noted > 0)
    }
}
