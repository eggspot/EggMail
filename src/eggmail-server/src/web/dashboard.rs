use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aws_lc_rs::digest::{SHA256, digest};
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use eggmail_core::hex;
use http::header::{self, HeaderMap, HeaderValue};
use http::{StatusCode, Uri};

const DIRECTORY_NAME: &str = "wwwroot";
const SHELL: &str = "/index.html";
const ASSETS: &str = "/assets/";
const SERVER_PATHS: [&str; 2] = ["/readyz", "/metrics"];
const KEPT_FOR_A_YEAR: &str = "public, max-age=31536000, immutable";
const ALWAYS_CHECKED: &str = "no-cache";
const TAG_BYTES: usize = 16;

struct DashboardFile {
    content: Bytes,
    content_type: &'static str,
    cache_control: &'static str,
    tag: HeaderValue,
}

#[derive(Default)]
pub struct DashboardFiles(HashMap<String, DashboardFile>);

impl DashboardFiles {
    pub fn directory_of_this_server() -> io::Result<PathBuf> {
        Ok(std::env::current_exe()?.with_file_name(DIRECTORY_NAME))
    }

    pub fn load(directory: &Path) -> io::Result<Self> {
        let mut files = Self::default();
        if directory.is_dir() {
            files.add_directory(directory, "")?;
        }

        Ok(files)
    }

    pub fn has_pages(&self) -> bool {
        self.0.contains_key(SHELL)
    }

    fn add_directory(&mut self, directory: &Path, path: &str) -> io::Result<()> {
        for entry in std::fs::read_dir(directory)? {
            let entry = entry?;
            let path = format!("{path}/{}", entry.file_name().to_string_lossy());
            let kind = entry.file_type()?;
            if kind.is_dir() {
                self.add_directory(&entry.path(), &path)?;
            } else if kind.is_file() {
                self.0.insert(path.clone(), DashboardFile::new(&path, std::fs::read(entry.path())?));
            }
        }

        Ok(())
    }

    fn find(&self, path: &str) -> Option<&DashboardFile> {
        if let Some(file) = self.0.get(path) {
            return Some(file);
        }

        let is_a_page = !["/api/", ASSETS].iter().any(|start| path.starts_with(start)) && !SERVER_PATHS.contains(&path);
        self.0.get(SHELL).filter(|_| is_a_page)
    }
}

impl DashboardFile {
    fn new(path: &str, content: Vec<u8>) -> Self {
        let tag = hex::encode(&digest(&SHA256, &content).as_ref()[..TAG_BYTES]);
        Self {
            content: content.into(),
            content_type: content_type_of(path),
            cache_control: if path.starts_with(ASSETS) { KEPT_FOR_A_YEAR } else { ALWAYS_CHECKED },
            tag: HeaderValue::try_from(format!("\"{tag}\"")).expect("a hexadecimal tag is a header value"),
        }
    }

    fn is_known_to(&self, headers: &HeaderMap) -> bool {
        let known = headers.get_all(header::IF_NONE_MATCH).iter().filter_map(|tags| tags.to_str().ok());
        known.flat_map(|tags| tags.split(',')).any(|tag| tag.trim().trim_start_matches("W/") == self.tag)
    }
}

fn content_type_of(path: &str) -> &'static str {
    match path.rsplit_once('.').map(|(_, extension)| extension) {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "map") => "application/json",
        Some("webmanifest") => "application/manifest+json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

pub(super) async fn answer(State(files): State<Arc<DashboardFiles>>, uri: Uri, headers: HeaderMap) -> Response {
    let Some(file) = files.find(uri.path()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let caching = [
        (header::CACHE_CONTROL, HeaderValue::from_static(file.cache_control)),
        (header::ETAG, file.tag.clone()),
    ];
    if file.is_known_to(&headers) {
        return (StatusCode::NOT_MODIFIED, caching).into_response();
    }

    let content_type = [(header::CONTENT_TYPE, HeaderValue::from_static(file.content_type))];
    (caching, content_type, file.content.clone()).into_response()
}
