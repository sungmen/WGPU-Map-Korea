//! Small local-only preview server replacing the Python http.server command.
use anyhow::{Context, Result};
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};
fn resolve(root: &Path, url: &str) -> Option<PathBuf> {
    let path = url.split('?').next()?;
    if !path.starts_with('/') || path.contains(['%', '\\']) {
        return None;
    }
    let mut file = root.join(path.trim_start_matches('/'));
    if file.is_dir() {
        file = file.join("index.html");
    }
    let canonical = file.canonicalize().ok()?;
    canonical.starts_with(root).then_some(canonical)
}
fn mounted(root: &Path, data: Option<&Path>, url: &str) -> Option<PathBuf> {
    if let Some(path) = url.strip_prefix("/data/korea/") {
        let data = data?;
        let name = data.file_name()?.to_str()?;
        let relative = path.strip_prefix(name)?.strip_prefix('/')?;
        return resolve(data, &format!("/{relative}"));
    }
    resolve(root, url)
}
fn connection(mut stream: TcpStream, root: &Path, data: Option<&Path>) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let mut header = Vec::new();
    let mut buffer = [0; 1024];
    loop {
        let n = stream.read(&mut buffer)?;
        if n == 0 {
            return Ok(());
        }
        header.extend_from_slice(&buffer[..n]);
        if header.len() > 8192 {
            stream.write_all(b"HTTP/1.1 431 Request Header Fields Too Large\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
            return Ok(());
        }
        if header.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    let request = std::str::from_utf8(&header)?
        .lines()
        .next()
        .context("Request")?;
    let parts: Vec<_> = request.split_whitespace().collect();
    let file = (parts.len() >= 2 && (parts[0] == "GET" || parts[0] == "HEAD"))
        .then(|| mounted(root, data, parts[1]))
        .flatten();
    if let Some(path) = file {
        let mut file = fs::File::open(&path)?;
        let length = file.metadata()?.len();
        let mime = match path.extension().and_then(|e| e.to_str()) {
            Some("html") => "text/html; charset=utf-8",
            Some("js" | "mjs") => "text/javascript",
            Some("wasm") => "application/wasm",
            Some("css") => "text/css",
            Some("json" | "geojson") => "application/json",
            Some("png") => "image/png",
            _ => "application/octet-stream",
        };
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {length}\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n"
        )?;
        if parts[0] == "GET" {
            std::io::copy(&mut file, &mut stream)?;
        }
    } else {
        stream.write_all(
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )?;
    }
    Ok(())
}
pub fn serve(folder: &Path, port: u16, data: Option<&Path>) -> Result<()> {
    let root = folder.canonicalize()?;
    let data = data.map(Path::canonicalize).transpose()?;
    if let Some(data) = &data {
        anyhow::ensure!(
            data.join("manifest.json").is_file(),
            "National data root requires manifest.json"
        );
    }
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    println!(
        "http://127.0.0.1:{port}/{}",
        if data.is_some() { "beta_3/" } else { "beta_2/" }
    );
    // Eight streaming workers and at most 32 waiting sockets bound threads and
    // per-connection buffers even during rapid national map navigation.
    let (sender, receiver) = mpsc::sync_channel::<TcpStream>(32);
    let receiver = Arc::new(Mutex::new(receiver));
    for _ in 0..8 {
        let root = root.clone();
        let data = data.clone();
        let receiver = receiver.clone();
        std::thread::spawn(move || {
            loop {
                let stream = receiver.lock().unwrap().recv();
                let Ok(stream) = stream else { break };
                let _ = connection(stream, &root, data.as_deref());
            }
        });
    }
    for stream in listener.incoming() {
        let stream = stream?;
        sender.send(stream)?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_path_cannot_escape_root() {
        let root = std::env::temp_dir().join(format!("wgpu-serve-test-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("index.html"), b"map").unwrap();
        let canonical = root.canonicalize().unwrap();
        assert_eq!(
            resolve(&canonical, "/?x=1"),
            Some(canonical.join("index.html"))
        );
        assert!(resolve(&canonical, "/../outside.html").is_none());
        assert!(resolve(&canonical, "/%2e%2e/outside.html").is_none());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn national_mount_requires_exact_dataset_and_confines_paths() {
        let base = std::env::temp_dir().join(format!("wgpu-mount-test-{}", std::process::id()));
        let data = base.join("korea-2026");
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("manifest.json"), b"{}").unwrap();
        let root = base.canonicalize().unwrap();
        let data = data.canonicalize().unwrap();
        assert_eq!(
            mounted(
                &root,
                Some(&data),
                "/data/korea/korea-2026/manifest.json?x=1"
            ),
            Some(data.join("manifest.json"))
        );
        assert!(
            mounted(
                &root,
                Some(&data),
                "/data/korea/korea-2026evil/manifest.json"
            )
            .is_none()
        );
        assert!(mounted(&root, Some(&data), "/data/korea/korea-2026/../outside").is_none());
        assert!(mounted(&root, None, "/data/korea/korea-2026/manifest.json").is_none());
        fs::remove_dir_all(base).unwrap();
    }
}
