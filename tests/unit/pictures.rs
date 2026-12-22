//! The places pictures are kept in (bugfield::pictures): a folder and a bucket do the same; the
//! bucket's requests are signed as its service asks, and its failures are told.

use std::path::Path;

use bugfield::config::{BucketSettings, PhotoSettings};
use bugfield::photo::Photo;
use bugfield::pictures::{Bucket, Pictures, Signed, sign};

use crate::common::bucket::FakeBucket;

fn photo(n: u8) -> Photo {
    Photo {
        picture: vec![n; 70_000],
        small: vec![n + 1; 900],
    }
}

fn in_bucket(settings: BucketSettings) -> anyhow::Result<Pictures> {
    let settings = PhotoSettings {
        bucket: Some(settings),
        ..Default::default()
    };
    Pictures::open(Path::new("/nowhere"), &settings)
}

/// The signatures of Amazon's own examples (Signature Version 4, requests without a body).
#[test]
fn requests_are_signed_as_the_service_documents() {
    let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    for (query, signature) in [
        (
            "lifecycle=",
            "fea454ca298b7da1c68078a5d1bdbfbbe0d65c699e0f91ac7a200a0136783543",
        ),
        (
            "max-keys=2&prefix=J",
            "34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7",
        ),
    ] {
        let request = Signed {
            method: "GET",
            host: "examplebucket.s3.amazonaws.com",
            path: "/",
            query,
            body_hash: empty,
            time: "20130524T000000Z",
        };
        let secret = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY";
        let said = sign(&request, "us-east-1", "AKIAIOSFODNN7EXAMPLE", secret);
        assert_eq!(
            said,
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, \
                 SignedHeaders=host;x-amz-content-sha256;x-amz-date, Signature={signature}"
            )
        );
    }
}

/// Kept, listed over several pages, replaced and removed, in both places alike.
#[tokio::test]
async fn both_places_keep_pictures_alike() {
    let folder = tempfile::tempdir().unwrap();
    let bucket = FakeBucket::start().await;
    let settings = PhotoSettings::default();
    let read = |pictures: &Pictures, code: i64, small: bool| match pictures.file(code, small) {
        Some(file) => std::fs::read(file).ok(),
        None => {
            let name = if small {
                format!("photos/thumb/{code}")
            } else {
                format!("photos/{code}")
            };
            bucket.state().files.get(&name).cloned()
        }
    };
    for pictures in [
        Pictures::open(folder.path(), &settings).unwrap(),
        in_bucket(bucket.settings(folder.path())).unwrap(),
    ] {
        assert!(pictures.codes().await.unwrap().is_empty());
        pictures.remove(1).await.unwrap();
        for code in 10..15 {
            pictures.put(code, &photo(code as u8)).await.unwrap();
        }
        assert_eq!(read(&pictures, 12, false), Some(vec![12; 70_000]));
        assert_eq!(read(&pictures, 12, true), Some(vec![13; 900]));
        pictures.put(12, &photo(50)).await.unwrap();
        assert_eq!(read(&pictures, 12, true), Some(vec![51; 900]));
        let codes: Vec<i64> = pictures.codes().await.unwrap().into_iter().collect();
        assert_eq!(codes, [10, 11, 12, 13, 14]);
        for code in [10, 12, 14, 12] {
            pictures.remove(code).await.unwrap();
        }
        assert_eq!(read(&pictures, 12, false), None);
        assert_eq!(read(&pictures, 12, true), None);
        let codes: Vec<i64> = pictures.codes().await.unwrap().into_iter().collect();
        assert_eq!(codes, [11, 13]);
    }
    assert_eq!(
        bucket.names(),
        [
            "photos/11",
            "photos/13",
            "photos/thumb/11",
            "photos/thumb/13"
        ]
    );
}

/// Files that are no pictures of a code are not listed, in neither place.
#[tokio::test]
async fn other_files_are_left_out_of_the_list() {
    let folder = tempfile::tempdir().unwrap();
    let photos = folder.path().join("photos");
    std::fs::create_dir_all(photos.join("thumb")).unwrap();
    std::fs::create_dir_all(photos.join("77")).unwrap();
    let bucket = FakeBucket::start().await;
    for name in [
        "5",
        "thumb/6",
        "notes.txt",
        "-7",
        "8.webp",
        "thumb/x",
        "99999999999999999999",
    ] {
        std::fs::write(photos.join(name), b"x").unwrap();
        let name = format!("photos/{name}");
        bucket.state().files.insert(name, b"x".to_vec());
    }
    bucket.state().files.insert("9".into(), b"x".to_vec());
    let settings = PhotoSettings::default();
    for pictures in [
        Pictures::open(folder.path(), &settings).unwrap(),
        in_bucket(bucket.settings(folder.path())).unwrap(),
    ] {
        let codes: Vec<i64> = pictures.codes().await.unwrap().into_iter().collect();
        assert_eq!(codes, [5, 6]);
    }
}

/// A bucket that refuses, fails or is not there is an error with the reason; the secret is
/// in none of them.
#[tokio::test]
async fn a_buckets_failures_are_told() {
    let folder = tempfile::tempdir().unwrap();
    let bucket = FakeBucket::start().await;
    let wrong = in_bucket(bucket.settings_with(folder.path(), "the-id\nwrong\n")).unwrap();
    let said = wrong.remove(1).await.unwrap_err().to_string();
    assert!(said.contains("403 SignatureDoesNotMatch"), "{said}");
    assert!(!said.contains("wrong"), "{said}");
    assert!(!format!("{wrong:?}").contains("wrong"), "{wrong:?}");

    let pictures = in_bucket(bucket.settings(folder.path())).unwrap();
    for method in ["PUT", "GET", "DELETE"] {
        bucket.state().failing = Some((method, ""));
        let failed = match method {
            "PUT" => pictures.put(1, &photo(1)).await.unwrap_err(),
            "GET" => pictures.codes().await.unwrap_err(),
            _ => pictures.remove(1).await.unwrap_err(),
        };
        assert!(failed.to_string().contains("500 InternalError"), "{failed}");
    }

    let gone = BucketSettings {
        endpoint: "http://127.0.0.1:1".into(),
        ..bucket.settings(folder.path())
    };
    in_bucket(gone).unwrap().codes().await.unwrap_err();
}

/// Only TLS leads off this computer, and a key file has two lines.
#[tokio::test]
async fn settings_of_a_bucket_are_checked() {
    let folder = tempfile::tempdir().unwrap();
    let bucket = FakeBucket::start().await;
    let with = |endpoint: &str, name: &str| BucketSettings {
        endpoint: endpoint.into(),
        name: name.into(),
        ..bucket.settings(folder.path())
    };
    for (endpoint, name, fine) in [
        ("https://account.r2.cloudflarestorage.com", "wall", true),
        ("https://account.r2.cloudflarestorage.com/", "wall-2", true),
        ("http://account.r2.cloudflarestorage.com", "wall", false),
        ("http://127.0.0.1.example:80", "wall", false),
        ("account.r2.cloudflarestorage.com", "wall", false),
        ("https://", "wall", false),
        ("https://host:port", "wall", false),
        ("https://host/path", "wall", false),
        ("https://host", "", false),
        ("https://host", "a/b", false),
    ] {
        let opened = Bucket::open(&with(endpoint, name));
        assert_eq!(opened.is_ok(), fine, "{endpoint} {name:?}");
    }
    for key in ["", "only-an-id\n", "id\nsecret\nmore\n"] {
        assert!(
            Bucket::open(&bucket.settings_with(folder.path(), key)).is_err(),
            "{key:?}"
        );
    }
    let missing = BucketSettings {
        key: folder.path().join("none.key"),
        ..bucket.settings(folder.path())
    };
    assert!(Bucket::open(&missing).is_err());
}
