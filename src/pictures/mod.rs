//! Where the Photo Wall's pictures are kept: a folder beside the database, from which the dispatch
//! gives them out (net::http), or a bucket ([photos.bucket]) that players read at its own address
//! and only this server writes. Each photo has two files, named as the game asks for them under
//! [public] photo_share_cdn_url: `<code>` and the small `thumb/<code>`; in a bucket both are in
//! `photos/`, so that rules for its address can name them.

mod bucket;

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::fs;

pub use bucket::{Bucket, Signed, sign};

use crate::config::PhotoSettings;
use crate::photo::Photo;

const SMALL: &str = "thumb";
/// Their place in a bucket.
const IN_BUCKET: &str = "photos/";

#[derive(Debug, Clone)]
pub enum Pictures {
    Folder(PathBuf),
    Bucket(Arc<Bucket>),
}

/// A picture's file name in either place.
fn name(code: i64, small: bool) -> String {
    if small {
        format!("{SMALL}/{code}")
    } else {
        code.to_string()
    }
}

/// The code a file name stands for, None for another file.
fn code_of(name: &str) -> Option<i64> {
    let digits = name.strip_prefix("thumb/").unwrap_or(name);
    let plain = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    plain.then(|| digits.parse().ok()).flatten()
}

impl Pictures {
    /// The place the settings name; an error when the bucket's key does not read.
    pub fn open(var: &Path, settings: &PhotoSettings) -> anyhow::Result<Self> {
        Ok(match &settings.bucket {
            Some(bucket) => Self::Bucket(Arc::new(Bucket::open(bucket)?)),
            None => Self::Folder(var.join("photos")),
        })
    }

    /// Keeps a photo's two pictures.
    pub async fn put(&self, code: i64, photo: &Photo) -> io::Result<()> {
        for (small, bytes) in [(true, &photo.small), (false, &photo.picture)] {
            let name = name(code, small);
            match self {
                Self::Folder(folder) => {
                    fs::create_dir_all(folder.join(SMALL)).await?;
                    fs::write(folder.join(name), bytes).await?;
                }
                Self::Bucket(bucket) => bucket.put(&format!("{IN_BUCKET}{name}"), bytes).await?,
            }
        }
        Ok(())
    }

    /// The file of a photo's picture, or of its small one; None when they are in a bucket.
    pub fn file(&self, code: i64, small: bool) -> Option<PathBuf> {
        match self {
            Self::Folder(folder) => Some(folder.join(name(code, small))),
            Self::Bucket(_) => None,
        }
    }

    /// Removes a photo's pictures; one that is gone already is no matter.
    pub async fn remove(&self, code: i64) -> io::Result<()> {
        for small in [false, true] {
            let name = name(code, small);
            match self {
                Self::Folder(folder) => {
                    found(fs::remove_file(folder.join(name)).await)?;
                }
                Self::Bucket(bucket) => bucket.remove(&format!("{IN_BUCKET}{name}")).await?,
            }
        }
        Ok(())
    }

    /// The codes there are pictures of; other files are left out.
    pub async fn codes(&self) -> io::Result<BTreeSet<i64>> {
        let names = match self {
            Self::Folder(folder) => {
                let mut names = files_in(folder, "").await?;
                names.extend(files_in(&folder.join(SMALL), "thumb/").await?);
                names
            }
            Self::Bucket(bucket) => {
                let names = bucket.names().await?.into_iter();
                let ours = names.filter_map(|n| Some(n.strip_prefix(IN_BUCKET)?.to_owned()));
                ours.collect()
            }
        };
        Ok(names.iter().filter_map(|name| code_of(name)).collect())
    }
}

/// What was asked of a file, None when there is no such file.
fn found<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(found) => Ok(Some(found)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// The names of a folder's files behind `prefix`; none when there is no such folder.
async fn files_in(folder: &Path, prefix: &str) -> io::Result<Vec<String>> {
    let mut names = vec![];
    let Some(mut files) = found(fs::read_dir(folder).await)? else {
        return Ok(names);
    };
    while let Some(file) = files.next_entry().await? {
        if file.file_type().await?.is_file()
            && let Some(name) = file.file_name().to_str()
        {
            names.push(format!("{prefix}{name}"));
        }
    }
    Ok(names)
}
