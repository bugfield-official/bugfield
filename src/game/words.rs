//! The word filter: the operator's list of words nobody is to read.
//!
//! `<var>/words.txt` holds one word or phrase a line; empty lines and those starting with # are
//! skipped. The server looks at the file every mail::OUTBOX_EVERY_S and reads it again when it
//! changed; without one nothing is filtered. A line longer than WORD_MAX characters is left out.
//!
//!   chat                                              each word becomes MASK, for the sender too
//!   names, statuses, photo titles and tags,           refused BAD_WORD ("Sensitive words are not
//!   party and pet names                               allowed.")
//!
//! What only its writer reads is not looked at (friend nicknames, names of furniture presets).
//!
//! Capital and full-width letters count as the plain ones. In scripts that put spaces between
//! words, a listed word is found as a whole word: "cat" in "a cat!", not in "category". Chinese,
//! Japanese and Thai put none, and Korean adds endings, so there it is found anywhere.

use std::path::Path;
use std::time::SystemTime;

use super::{Ctx, Game, HandlerResult};
use crate::ensure;
use crate::log;
use crate::proto::Status;

/// What a word in a message becomes, however long it is.
pub const MASK: &str = "**";
/// The longest word taken from the list (characters).
pub const WORD_MAX: usize = 60;

/// The words of the list, longest first, their letters folded.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Words(Vec<Vec<char>>);

/// A letter as it is compared: small, and plain where it is full-width.
fn fold(c: char) -> char {
    let plain = match c {
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
        other => other,
    };
    let mut small = plain.to_lowercase();
    match (small.next(), small.next()) {
        (Some(one), None) => one,
        _ => plain,
    }
}

/// Whether a character belongs to a word of a script that puts spaces between words.
fn in_spaced_word(c: char) -> bool {
    let unspaced = matches!(c,
        '\u{0E00}'..='\u{0EFF}'         // Thai, Lao
        | '\u{1100}'..='\u{11FF}'       // Korean letters
        | '\u{3040}'..='\u{30FF}'       // Japanese kana
        | '\u{3130}'..='\u{318F}'       // Korean letters
        | '\u{3400}'..='\u{9FFF}'       // Chinese characters
        | '\u{AC00}'..='\u{D7FF}'       // Korean syllables
        | '\u{F900}'..='\u{FAFF}'       // Chinese characters
        | '\u{20000}'..='\u{3FFFF}');
    c.is_alphanumeric() && !unspaced
}

impl Words {
    pub fn read(list: &str) -> Self {
        let mut words: Vec<Vec<char>> = (list.trim_start_matches('\u{FEFF}').lines())
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(|line| line.chars().map(fold).collect::<Vec<char>>())
            .filter(|word| word.len() <= WORD_MAX)
            .collect();
        words.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        words.dedup();
        Self(words)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// How long the longest listed word is that starts at `at` in a folded text.
    fn starting(&self, text: &[char], at: usize) -> Option<usize> {
        let joined = |i: usize| {
            i > 0 && i < text.len() && in_spaced_word(text[i - 1]) && in_spaced_word(text[i])
        };
        (self.0.iter())
            .find(|w| text[at..].starts_with(w) && !joined(at) && !joined(at + w.len()))
            .map(Vec::len)
    }

    /// Whether a listed word is in the text.
    pub fn found_in(&self, text: &str) -> bool {
        let folded: Vec<char> = text.chars().map(fold).collect();
        (0..folded.len()).any(|at| self.starting(&folded, at).is_some())
    }

    /// The text with every listed word as MASK.
    pub fn masked(&self, text: &str) -> String {
        let folded: Vec<char> = text.chars().map(fold).collect();
        let mut out = String::with_capacity(text.len());
        let mut left = text.chars();
        let mut at = 0;
        while let Some(c) = left.next() {
            match self.starting(&folded, at) {
                Some(long) => {
                    out.push_str(MASK);
                    left.by_ref().take(long - 1).for_each(drop);
                    at += long;
                }
                None => {
                    out.push(c);
                    at += 1;
                }
            }
        }
        out
    }
}

/// The list as last read, and which state of the file that was.
#[derive(Debug, Default)]
pub struct List {
    pub words: Words,
    file: Stamp,
}

/// When a file changed last and how long it is; None: there is none.
type Stamp = Option<(SystemTime, u64)>;

async fn stamp(path: &Path) -> std::io::Result<Stamp> {
    match tokio::fs::metadata(path).await {
        Ok(file) => Ok(Some((file.modified()?, file.len()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// The list, if the file is another than `known`.
async fn changed(path: &Path, known: Stamp) -> std::io::Result<Option<List>> {
    let file = stamp(path).await?;
    if file == known {
        return Ok(None);
    }
    let words = match file {
        Some(_) => Words::read(&String::from_utf8_lossy(&tokio::fs::read(path).await?)),
        None => Words::default(),
    };
    Ok(Some(List { words, file }))
}

/// Reads the list again if its file changed. A file that cannot be read leaves the last list.
pub fn refresh(game: &mut Game) {
    let (path, known) = (game.shared.settings.words_path(), game.world.words.file);
    game.defer(
        async move { changed(&path, known).await },
        |game, list| match list {
            Ok(None) => {}
            Ok(Some(list)) => {
                log!(game.shared.log, "word-list", words = list.words.len());
                game.world.words = list;
            }
            Err(e) => log!(game.shared.log, "word-list-error", why = e.to_string()),
        },
    );
}

/// Refuses a text others will read when a listed word is in it.
pub fn allowed(ctx: &Ctx, what: &str, text: &str) -> HandlerResult {
    ensure!(
        !ctx.world.words.words.found_in(text),
        Status::BadWord,
        "a listed word in the {what}"
    );
    Ok(())
}
