use velox_protocol::{Auth, FileSystem, WebDavFileSystem};

fn pattern_byte(index: u64) -> u8 {
    (index % 251) as u8
}

fn check_chunk(actual: &[u8], offset: u64) -> Result<(), String> {
    for (i, byte) in actual.iter().enumerate() {
        let expected = pattern_byte(offset + i as u64);
        if *byte != expected {
            return Err(format!(
                "pattern mismatch at {}: got {}, expected {}",
                offset + i as u64,
                byte,
                expected
            ));
        }
    }
    Ok(())
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 5 {
        eprintln!("usage: webdav_probe <basic|digest> <url> <user> <password>");
        std::process::exit(2);
    }
    let mode = &args[1];
    let url = &args[2];
    let auth = match mode.as_str() {
        "basic" => Auth::basic(&args[3], &args[4]),
        "digest" => Auth::digest(&args[3], &args[4]),
        _ => {
            eprintln!("unknown auth mode: {mode}");
            std::process::exit(2);
        }
    };
    if let Err(err) = run(url, auth).await {
        eprintln!("webdav probe ({mode}) failed: {err}");
        std::process::exit(1);
    }
    println!("webdav probe ({mode}) ok");
}

async fn run(url: &str, auth: Auth) -> Result<(), String> {
    let fs = WebDavFileSystem::new(url, auth).map_err(|e| e.to_string())?;
    fs.check().await.map_err(|e| e.to_string())?;
    let mut listing = fs.list("").await.map_err(|e| e.to_string())?;
    let mut names = Vec::new();
    while let Some(batch) = listing.next_batch().await {
        for entry in batch.map_err(|e| e.to_string())? {
            names.push(entry.name);
        }
    }
    for expected in ["hello.txt", "sub", "media.bin", "fresh.bin"] {
        if !names.iter().any(|name| name == expected) {
            return Err(format!("missing {expected} in root listing: {names:?}"));
        }
    }
    let hello = fs.stat("hello.txt").await.map_err(|e| e.to_string())?;
    if hello.size != Some(13) {
        return Err(format!("unexpected hello.txt size: {:?}", hello.size));
    }
    let small = fs
        .read_small("hello.txt", 1024)
        .await
        .map_err(|e| e.to_string())?;
    if &small[..] != b"hello webdav\n" {
        return Err("hello.txt content mismatch".to_string());
    }
    let nested = fs
        .read_small("sub/nested.bin", 1024)
        .await
        .map_err(|e| e.to_string())?;
    if &nested[..] != b"nested\n" {
        return Err("sub/nested.bin content mismatch".to_string());
    }
    let source = fs.open("media.bin").await.map_err(|e| e.to_string())?;
    if source.content_length() != 1024 * 1024 {
        return Err(format!(
            "media.bin size mismatch: {}",
            source.content_length()
        ));
    }
    for (offset, len) in [(0u64, 32usize), (500_000, 4096), (1024 * 1024 - 16, 16)] {
        let chunk = source
            .read_at(offset, len)
            .await
            .map_err(|e| e.to_string())?;
        if chunk.len() != len {
            return Err(format!("short read at {offset}: {}", chunk.len()));
        }
        check_chunk(&chunk, offset)?;
    }
    let fresh = fs.open("fresh.bin").await.map_err(|e| e.to_string())?;
    if fresh.content_length() != 1024 * 1024 {
        return Err(format!(
            "fresh.bin size mismatch: {}",
            fresh.content_length()
        ));
    }
    for (offset, len) in [(0u64, 32usize), (500_000, 4096), (1024 * 1024 - 16, 16)] {
        let chunk = fresh
            .read_at(offset, len)
            .await
            .map_err(|e| e.to_string())?;
        if chunk.len() != len {
            return Err(format!("fresh.bin short read at {offset}: {}", chunk.len()));
        }
        check_chunk(&chunk, offset)?;
    }
    Ok(())
}
