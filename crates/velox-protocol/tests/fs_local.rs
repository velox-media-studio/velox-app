use std::time::{SystemTime, UNIX_EPOCH};
use velox_protocol::{EntryKind, FileSystem, LocalFileSystem, ProtocolError, DEFAULT_LIST_BATCH};

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "velox-fs-{name}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[tokio::test]
async fn local_list_is_batched_and_preserves_names() {
    let root = temp_dir("list");
    let sub = root.join("子目录");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join("Movie Name.txt"), b"hello").unwrap();
    std::fs::write(root.join(".hidden"), b"secret").unwrap();
    for i in 0..(DEFAULT_LIST_BATCH + 5) {
        std::fs::write(root.join(format!("f{i:03}.bin")), b"x").unwrap();
    }
    let fs = LocalFileSystem::new(&root);
    let mut listing = fs.list("").await.unwrap();
    let mut entries = Vec::new();
    let mut batches = 0;
    while let Some(batch) = listing.next_batch().await {
        let batch = batch.unwrap();
        batches += 1;
        entries.extend(batch);
    }
    assert_eq!(listing.skipped(), 0);
    assert!(batches >= 2);
    assert_eq!(entries.len(), DEFAULT_LIST_BATCH + 7);
    let sub_entry = entries.iter().find(|e| e.name == "子目录").unwrap();
    assert_eq!(sub_entry.path, "子目录");
    assert_eq!(sub_entry.kind, EntryKind::Directory);
    assert_eq!(sub_entry.size, None);
    assert_eq!(sub_entry.hidden, Some(false));
    let hidden = entries.iter().find(|e| e.name == ".hidden").unwrap();
    assert_eq!(hidden.hidden, Some(true));
    let nested = fs.stat("子目录/Movie Name.txt").await.unwrap();
    assert_eq!(nested.name, "Movie Name.txt");
    assert_eq!(nested.path, "子目录/Movie Name.txt");
    assert_eq!(nested.size, Some(5));
    assert_eq!(nested.kind, EntryKind::File);
    assert!(nested.modified.is_some());
    assert_eq!(nested.etag, None);
    std::fs::remove_dir_all(&root).unwrap();
}

#[tokio::test]
async fn local_rejects_invalid_paths() {
    let root = temp_dir("paths");
    let fs = LocalFileSystem::new(&root);
    for bad in ["/a", "a/", "a//b", ".", "..", "a/../b", "a/./b", "a\\b"] {
        let err = fs.stat(bad).await.unwrap_err();
        assert!(
            matches!(err, ProtocolError::InvalidPath(_)),
            "{bad}: {err:?}"
        );
        let err = fs.list(bad).await.err().unwrap();
        assert!(
            matches!(err, ProtocolError::InvalidPath(_)),
            "{bad}: {err:?}"
        );
    }
    std::fs::remove_dir_all(&root).unwrap();
}

#[tokio::test]
async fn local_open_and_read_small() {
    let root = temp_dir("open");
    std::fs::write(root.join("small.nfo"), b"metadata").unwrap();
    std::fs::write(root.join("big.bin"), vec![7u8; 100]).unwrap();
    let fs = LocalFileSystem::new(&root);
    let root_entry = fs.stat("").await.unwrap();
    assert_eq!(root_entry.name, "");
    assert_eq!(root_entry.path, "");
    assert_eq!(root_entry.kind, EntryKind::Directory);
    assert_eq!(
        &fs.read_small("small.nfo", 8).await.unwrap()[..],
        b"metadata"
    );
    let err = fs.read_small("small.nfo", 7).await.unwrap_err();
    assert!(matches!(err, ProtocolError::TooLarge(_)));
    let source = fs.open("big.bin").await.unwrap();
    assert_eq!(source.content_length(), 100);
    let bytes = source.read_at(90, 20).await.unwrap();
    assert_eq!(&bytes[..], &[7u8; 10]);
    let err = match fs.open("missing.bin").await {
        Ok(_) => panic!("unexpected success"),
        Err(err) => err,
    };
    assert!(matches!(err, ProtocolError::NotFound(_)));
    std::fs::remove_dir_all(&root).unwrap();
}

#[tokio::test]
async fn local_check_distinguishes_errors() {
    let root = temp_dir("check");
    let fs = LocalFileSystem::new(&root);
    fs.check().await.unwrap();
    let missing = LocalFileSystem::new(root.join("nope"));
    assert!(matches!(
        missing.check().await,
        Err(ProtocolError::NotFound(_))
    ));
    let file = root.join("file");
    std::fs::write(&file, b"x").unwrap();
    let not_dir = LocalFileSystem::new(&file);
    assert!(matches!(
        not_dir.check().await,
        Err(ProtocolError::NotSupportedServer(_))
    ));
    std::fs::remove_dir_all(&root).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn local_symlinks_follow_targets_and_broken_links_are_skipped() {
    use std::os::unix::fs::symlink;
    let root = temp_dir("links");
    std::fs::write(root.join("target.txt"), b"hello").unwrap();
    std::fs::create_dir(root.join("realdir")).unwrap();
    symlink(root.join("target.txt"), root.join("link.txt")).unwrap();
    symlink(root.join("realdir"), root.join("linkdir")).unwrap();
    symlink(root.join("missing"), root.join("broken")).unwrap();
    let fs = LocalFileSystem::new(&root);
    let mut listing = fs.list("").await.unwrap();
    let mut entries = Vec::new();
    while let Some(batch) = listing.next_batch().await {
        entries.extend(batch.unwrap());
    }
    assert_eq!(listing.skipped(), 1, "broken link must be skipped");
    assert!(entries.iter().all(|e| e.name != "broken"));
    let link_file = entries.iter().find(|e| e.name == "link.txt").unwrap();
    assert_eq!(link_file.kind, EntryKind::File);
    assert!(link_file.symlink);
    assert_eq!(link_file.size, Some(5));
    let link_dir = entries.iter().find(|e| e.name == "linkdir").unwrap();
    assert_eq!(link_dir.kind, EntryKind::Directory);
    assert!(link_dir.symlink);
    let normal = entries.iter().find(|e| e.name == "target.txt").unwrap();
    assert!(!normal.symlink);
    let stat = fs.stat("link.txt").await.unwrap();
    assert_eq!(stat.kind, EntryKind::File);
    assert!(stat.symlink);
    assert!(matches!(
        fs.stat("broken").await,
        Err(ProtocolError::NotFound(_))
    ));
    std::fs::remove_dir_all(&root).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn local_rejects_fifo_without_blocking() {
    let root = temp_dir("fifo");
    let fifo = root.join("pipe");
    let status = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap();
    assert!(status.success());
    let fs = LocalFileSystem::new(&root);
    let open = tokio::time::timeout(std::time::Duration::from_secs(2), fs.open("pipe"))
        .await
        .expect("open blocked on fifo");
    assert!(matches!(open, Err(ProtocolError::Unsupported(_))));
    let read = tokio::time::timeout(std::time::Duration::from_secs(2), fs.read_small("pipe", 10))
        .await
        .expect("read_small blocked on fifo");
    assert!(matches!(read, Err(ProtocolError::Unsupported(_))));
    std::fs::remove_dir_all(&root).unwrap();
}

#[cfg(windows)]
#[tokio::test]
async fn local_rejects_windows_colon_segments() {
    let root = temp_dir("colon");
    let fs = LocalFileSystem::new(&root);
    let err = fs.stat("C:evil").await.unwrap_err();
    assert!(matches!(err, ProtocolError::InvalidPath(_)));
    std::fs::remove_dir_all(&root).unwrap();
}
