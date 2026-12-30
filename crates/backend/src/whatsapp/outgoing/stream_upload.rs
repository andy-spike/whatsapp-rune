use super::*;
use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering};
use whatsapp_rust::wacore::upload::{EncryptedMediaInfo, UploadSource, encrypt_media_streaming};

pub(crate) const STREAM_UPLOAD_THRESHOLD_BYTES: u64 = 8 * 1024 * 1024;
pub(crate) const UPLOAD_MIN_THROUGHPUT_BYTES_PER_SEC: u64 = 131_072;
pub(crate) const MAX_UPLOAD_TIMEOUT: Duration = Duration::from_secs(7_200);
const TEMP_FILE_MAX_ATTEMPTS: usize = 64;
const ENCRYPT_WRITER_BUF_BYTES: usize = 64 * 1024;

static TEMP_UPLOAD_SEQ: AtomicU64 = AtomicU64::new(0);

pub(crate) fn upload_timeout_for(size_bytes: u64) -> Duration {
    let scaled_secs = (size_bytes / UPLOAD_MIN_THROUGHPUT_BYTES_PER_SEC)
        .min(MAX_UPLOAD_TIMEOUT.as_secs());
    UPLOAD_TIMEOUT.max(Duration::from_secs(scaled_secs))
}

pub(crate) struct TempEncryptedSource {
    path: PathBuf,
    len: u64,
}

impl TempEncryptedSource {
    #[cfg(test)]
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl UploadSource for TempEncryptedSource {
    fn len(&self) -> u64 {
        self.len
    }

    fn reader_from(&self, offset: u64) -> std::io::Result<Box<dyn Read + Send>> {
        use std::io::Seek;
        let mut file = std::fs::File::open(&self.path)?;
        file.seek(std::io::SeekFrom::Start(offset.min(self.len)))?;
        Ok(Box::new(file))
    }
}

impl Drop for TempEncryptedSource {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_file(&self.path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(error = %error, "could not remove temporary encrypted upload");
        }
    }
}

fn open_temp_encrypted_file(cache_dir: &Path) -> std::io::Result<(PathBuf, std::fs::File)> {
    let pid = std::process::id();
    for _ in 0..TEMP_FILE_MAX_ATTEMPTS {
        let seq = TEMP_UPLOAD_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = cache_dir.join(format!("tmp-upload-{pid}-{seq}.enc"));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "exhausted temporary upload file names",
    ))
}

pub(crate) fn encrypt_to_temp_file(
    cache_dir: &Path,
    source_path: &Path,
    media_type: MediaType,
) -> Result<(TempEncryptedSource, EncryptedMediaInfo), String> {
    let source_file = std::fs::File::open(source_path).map_err(|error| {
        tracing::warn!(error = %error, "could not open attachment for streaming upload");
        "Could not read the file".to_owned()
    })?;
    crate::domain::platform_fs::create_private_dir(cache_dir).map_err(|error| {
        tracing::warn!(error = %error, "could not create cache directory for streaming upload");
        "Could not prepare upload buffer".to_owned()
    })?;
    let (temp_path, temp_file) = open_temp_encrypted_file(cache_dir).map_err(|error| {
        tracing::warn!(error = %error, "could not create temporary file for streaming upload");
        "Could not prepare upload buffer".to_owned()
    })?;
    let mut guard = TempEncryptedSource {
        path: temp_path,
        len: 0,
    };
    let reader = std::io::BufReader::new(source_file.take(MAX_UPLOAD_BYTES.saturating_add(1)));
    let mut writer = std::io::BufWriter::with_capacity(ENCRYPT_WRITER_BUF_BYTES, temp_file);
    let info = encrypt_media_streaming(reader, &mut writer, media_type).map_err(|error| {
        tracing::warn!(error = %error, "could not encrypt attachment for streaming upload");
        "Could not encrypt the file".to_owned()
    })?;
    if info.file_length > MAX_UPLOAD_BYTES {
        return Err("Files larger than 2 GB cannot be sent".to_owned());
    }
    let temp_file = writer.into_inner().map_err(|error| {
        tracing::warn!(error = %error.error(), "could not flush encrypted upload buffer");
        "Could not prepare upload buffer".to_owned()
    })?;
    let len = temp_file
        .metadata()
        .map_err(|error| {
            tracing::warn!(error = %error, "could not stat temporary encrypted upload");
            "Could not prepare upload buffer".to_owned()
        })?
        .len();
    drop(temp_file);
    guard.len = len;
    Ok((guard, info))
}

async fn run_upload_with_timeout<F>(
    timeout: Duration,
    fut: F,
    label: &'static str,
) -> Result<UploadResponse, String>
where
    F: Future<Output = Result<UploadResponse, whatsapp_rust::ClientUploadError>>,
{
    match tokio::time::timeout(timeout, fut).await {
        Ok(Ok(uploaded)) => Ok(uploaded),
        Ok(Err(error)) => {
            tracing::warn!(error = %error, "{label} failed");
            Err(error.to_string())
        }
        Err(_) => {
            tracing::warn!("{label} timed out");
            Err("Upload timed out".to_owned())
        }
    }
}

async fn read_bounded_small_file(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, String> {
    use tokio::io::AsyncReadExt;
    let file = tokio::fs::File::open(path).await.map_err(|error| {
        tracing::warn!(error = %error, "could not read attachment for upload");
        "Could not read the file".to_owned()
    })?;
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .await
        .map_err(|error| {
            tracing::warn!(error = %error, "could not read attachment for upload");
            "Could not read the file".to_owned()
        })?;
    if bytes.len() as u64 > limit {
        Ok(None)
    } else {
        Ok(Some(bytes))
    }
}

pub(crate) async fn upload_bytes_media(
    core: &Core,
    client: &Client,
    bytes: Vec<u8>,
    media_type: MediaType,
) -> Result<UploadResponse, String> {
    let size_bytes = bytes.len() as u64;
    if size_bytes > MAX_UPLOAD_BYTES {
        return Err("Files larger than 2 GB cannot be sent".to_owned());
    }
    let permits = upload_memory_permits_for(size_bytes);
    let _budget = core
        .upload_memory_permits()
        .acquire_many(permits)
        .await
        .map_err(|_| "Upload canceled".to_owned())?;
    run_upload_with_timeout(
        upload_timeout_for(size_bytes),
        client.upload(bytes, media_type, UploadOptions::new()),
        "media upload",
    )
    .await
}

pub(crate) async fn upload_file_media(
    core: &Core,
    client: &Client,
    path: &Path,
    media_type: MediaType,
    size_bytes: u64,
) -> Result<UploadResponse, String> {
    if size_bytes > MAX_UPLOAD_BYTES {
        return Err("Files larger than 2 GB cannot be sent".to_owned());
    }
    if size_bytes <= STREAM_UPLOAD_THRESHOLD_BYTES {
        let permits = upload_memory_permits_for(size_bytes);
        let budget = core
            .upload_memory_permits()
            .acquire_many(permits)
            .await
            .map_err(|_| "Upload canceled".to_owned())?;
        match read_bounded_small_file(path, STREAM_UPLOAD_THRESHOLD_BYTES).await? {
            Some(bytes) => {
                let timeout = upload_timeout_for(bytes.len() as u64);
                return run_upload_with_timeout(
                    timeout,
                    client.upload(bytes, media_type, UploadOptions::new()),
                    "media upload",
                )
                .await;
            }
            None => drop(budget),
        }
    }
    let cache_dir = core.cache_dir.clone();
    let source_path = path.to_path_buf();
    let (encrypted, info) = tokio::task::spawn_blocking(move || {
        encrypt_to_temp_file(&cache_dir, &source_path, media_type)
    })
    .await
    .map_err(|error| {
        tracing::warn!(error = %error, "streaming encryption task failed");
        "Could not encrypt the file".to_owned()
    })??;
    let timeout = upload_timeout_for(info.file_length);
    run_upload_with_timeout(
        timeout,
        client.upload_stream(encrypted, info, media_type),
        "streaming media upload",
    )
    .await
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NewsletterUploadKind {
    Image,
    Video,
}

impl NewsletterUploadKind {
    pub(crate) fn upload_path(self) -> &'static str {
        match self {
            Self::Image => "/newsletter/newsletter-image",
            Self::Video => "/newsletter/newsletter-video",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NewsletterMediaUpload {
    pub url: String,
    pub direct_path: String,
    pub file_sha256: [u8; 32],
    pub file_length: u64,
}

#[derive(serde::Deserialize)]
struct RawNewsletterUploadResponse {
    url: String,
    direct_path: String,
}

pub(crate) fn base64_url_safe_no_pad(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((bytes.len() * 4).div_ceil(3));
    let (chunks, remainder) = bytes.as_chunks::<3>();
    for chunk in chunks {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8) | u32::from(chunk[2]);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        out.push(TABLE[(n & 0x3f) as usize] as char);
    }
    match remainder {
        [a] => {
            let n = u32::from(*a) << 16;
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        }
        [a, b] => {
            let n = (u32::from(*a) << 16) | (u32::from(*b) << 8);
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        }
        _ => {}
    }
    out
}

pub(crate) fn build_newsletter_upload_request(
    hostname: &str,
    kind: NewsletterUploadKind,
    auth: &str,
    token: &str,
) -> Result<whatsapp_rust::http::HttpRequest, String> {
    if hostname.is_empty()
        || hostname
            .chars()
            .any(|ch| ch.is_ascii_control() || ch.is_whitespace() || ch == '/' || ch == '@')
    {
        return Err("Invalid media host".to_owned());
    }
    let url = format!(
        "https://{hostname}{}/{token}?auth={auth}&token={token}",
        kind.upload_path()
    );
    Ok(whatsapp_rust::http::HttpRequest::post(url)
        .with_header("Content-Type", "application/octet-stream")
        .with_header("Origin", "https://web.whatsapp.com"))
}

pub(crate) fn parse_newsletter_upload_response(
    status: u16,
    body: &[u8],
    file_sha256: [u8; 32],
    file_length: u64,
) -> Result<NewsletterMediaUpload, String> {
    if !(200..300).contains(&status) {
        return Err(format!("Upload failed with HTTP {status}"));
    }
    let raw: RawNewsletterUploadResponse = serde_json::from_slice(body)
        .map_err(|error| format!("Invalid upload response: {error}"))?;
    if raw.url.is_empty() || raw.direct_path.is_empty() {
        return Err("Upload response missing media path".to_owned());
    }
    Ok(NewsletterMediaUpload {
        url: raw.url,
        direct_path: raw.direct_path,
        file_sha256,
        file_length,
    })
}

pub(crate) fn newsletter_image_message(
    upload: NewsletterMediaUpload,
    mimetype: String,
    jpeg_thumbnail: Vec<u8>,
    caption: Option<String>,
) -> wa::Message {
    let mut image = wa::message::ImageMessage::default();
    image.url = Some(upload.url);
    image.direct_path = Some(upload.direct_path);
    image.file_sha256 = Some(upload.file_sha256.to_vec());
    image.file_length = Some(upload.file_length);
    image.mimetype = Some(mimetype);
    image.jpeg_thumbnail = Some(jpeg_thumbnail);
    image.caption = caption;
    let mut message = wa::Message::default();
    message.image_message = MessageField::some(image);
    message
}

pub(crate) fn newsletter_video_message(
    upload: NewsletterMediaUpload,
    mimetype: String,
    jpeg_thumbnail: Vec<u8>,
    caption: Option<String>,
) -> wa::Message {
    let mut video = wa::message::VideoMessage::default();
    video.url = Some(upload.url);
    video.direct_path = Some(upload.direct_path);
    video.file_sha256 = Some(upload.file_sha256.to_vec());
    video.file_length = Some(upload.file_length);
    video.mimetype = Some(mimetype);
    video.jpeg_thumbnail = Some(jpeg_thumbnail);
    video.caption = caption;
    let mut message = wa::Message::default();
    message.video_message = MessageField::some(video);
    message
}

fn hash_file_streaming(path: &Path) -> Result<([u8; 32], u64), String> {
    use sha2::Digest;
    let file = std::fs::File::open(path).map_err(|error| {
        tracing::warn!(error = %error, "could not open newsletter media file");
        "Could not read the file".to_owned()
    })?;
    let mut reader = std::io::BufReader::with_capacity(
        ENCRYPT_WRITER_BUF_BYTES,
        file.take(MAX_UPLOAD_BYTES.saturating_add(1)),
    );
    let mut hasher = sha2::Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let read = reader.read(&mut buf).map_err(|error| {
            tracing::warn!(error = %error, "could not read newsletter media file");
            "Could not read the file".to_owned()
        })?;
        if read == 0 {
            break;
        }
        total = total.saturating_add(read as u64);
        if total > MAX_UPLOAD_BYTES {
            return Err("Files larger than 2 GB cannot be sent".to_owned());
        }
        hasher.update(&buf[..read]);
    }
    if total == 0 {
        return Err("Could not read the file".to_owned());
    }
    Ok((hasher.finalize().into(), total))
}

async fn upload_newsletter_bytes_with_hash(
    core: &Core,
    client: &Client,
    bytes: Vec<u8>,
    file_sha256: [u8; 32],
    kind: NewsletterUploadKind,
) -> Result<NewsletterMediaUpload, String> {
    let file_length = bytes.len() as u64;
    if file_length == 0 {
        return Err("Could not read the file".to_owned());
    }
    if file_length > MAX_UPLOAD_BYTES {
        return Err("Files larger than 2 GB cannot be sent".to_owned());
    }
    let permits = upload_memory_permits_for(file_length);
    let _budget = core
        .upload_memory_permits()
        .acquire_many(permits)
        .await
        .map_err(|_| "Upload canceled".to_owned())?;
    let token = base64_url_safe_no_pad(&file_sha256);
    let timeout = upload_timeout_for(file_length);
    let http = client.http_client().clone();
    let mut last_error: Option<String> = None;
    for attempt in 0..=1 {
        let media_conn = client
            .refresh_media_conn(attempt > 0)
            .await
            .map_err(|error| error.to_string())?;
        if media_conn.hosts.is_empty() {
            return Err("No media hosts available".to_owned());
        }
        let mut retry_with_fresh_auth = false;
        for host in &media_conn.hosts {
            let req = match build_newsletter_upload_request(
                &host.hostname,
                kind,
                &media_conn.auth,
                &token,
            ) {
                Ok(req) => req.with_body(bytes.clone()),
                Err(error) => {
                    last_error = Some(error);
                    continue;
                }
            };
            let response = match tokio::time::timeout(timeout, http.execute(req)).await {
                Ok(Ok(response)) => response,
                Ok(Err(error)) => {
                    tracing::warn!(error = %error, "newsletter media upload failed");
                    last_error = Some(error.to_string());
                    continue;
                }
                Err(_) => {
                    tracing::warn!("newsletter media upload timed out");
                    last_error = Some("Upload timed out".to_owned());
                    continue;
                }
            };
            let status = response.status_code;
            if (200..300).contains(&status) {
                return parse_newsletter_upload_response(
                    status,
                    &response.body,
                    file_sha256,
                    file_length,
                );
            }
            if matches!(status, 429 | 507) {
                return Err(format!("Upload failed with HTTP {status}"));
            }
            if matches!(status, 401 | 403) {
                if attempt == 0 {
                    retry_with_fresh_auth = true;
                    break;
                }
                return Err(format!("Upload failed with HTTP {status}"));
            }
            last_error = Some(format!("Upload failed with HTTP {status}"));
        }
        if !retry_with_fresh_auth {
            break;
        }
    }
    Err(last_error.unwrap_or_else(|| "Upload failed".to_owned()))
}

pub(crate) async fn upload_newsletter_bytes(
    core: &Core,
    client: &Client,
    bytes: Vec<u8>,
    kind: NewsletterUploadKind,
) -> Result<NewsletterMediaUpload, String> {
    use sha2::Digest;
    let file_sha256: [u8; 32] = sha2::Sha256::digest(&bytes).into();
    upload_newsletter_bytes_with_hash(core, client, bytes, file_sha256, kind).await
}

pub(crate) async fn upload_newsletter_file(
    core: &Core,
    client: &Client,
    path: &Path,
    kind: NewsletterUploadKind,
    size_bytes: u64,
) -> Result<NewsletterMediaUpload, String> {
    if size_bytes > MAX_UPLOAD_BYTES {
        return Err("Files larger than 2 GB cannot be sent".to_owned());
    }
    let source = path.to_path_buf();
    let (file_sha256, file_length) =
        tokio::task::spawn_blocking(move || hash_file_streaming(&source))
            .await
            .map_err(|error| {
                tracing::warn!(error = %error, "newsletter media hash task failed");
                "Could not read the file".to_owned()
            })??;
    let http = client.http_client().clone();
    if !http.supports_upload_streaming() {
        if file_length <= STREAM_UPLOAD_THRESHOLD_BYTES
            && let Some(bytes) =
                read_bounded_small_file(path, STREAM_UPLOAD_THRESHOLD_BYTES).await?
        {
            return upload_newsletter_bytes_with_hash(core, client, bytes, file_sha256, kind).await;
        }
        return Err("Streaming upload is not supported".to_owned());
    }
    let token = base64_url_safe_no_pad(&file_sha256);
    let timeout = upload_timeout_for(file_length);
    let mut last_error: Option<String> = None;
    for attempt in 0..=1 {
        let media_conn = client
            .refresh_media_conn(attempt > 0)
            .await
            .map_err(|error| error.to_string())?;
        if media_conn.hosts.is_empty() {
            return Err("No media hosts available".to_owned());
        }
        let mut retry_with_fresh_auth = false;
        for host in &media_conn.hosts {
            let req = match build_newsletter_upload_request(
                &host.hostname,
                kind,
                &media_conn.auth,
                &token,
            ) {
                Ok(req) => req,
                Err(error) => {
                    last_error = Some(error);
                    continue;
                }
            };
            let http_clone = http.clone();
            let path_clone = path.to_path_buf();
            let task = tokio::task::spawn_blocking(move || {
                let file = std::fs::File::open(&path_clone).map_err(|error| {
                    tracing::warn!(error = %error, "could not open newsletter media file");
                    "Could not read the file".to_owned()
                })?;
                http_clone
                    .execute_upload(req, Box::new(file.take(file_length)), file_length)
                    .map_err(|error| error.to_string())
            });
            let response = match tokio::time::timeout(timeout, task).await {
                Ok(Ok(Ok(response))) => response,
                Ok(Ok(Err(error))) => {
                    tracing::warn!(error = %error, "streaming newsletter upload failed");
                    last_error = Some(error);
                    continue;
                }
                Ok(Err(error)) => {
                    tracing::warn!(error = %error, "streaming newsletter upload task failed");
                    last_error = Some(error.to_string());
                    continue;
                }
                Err(_) => {
                    tracing::warn!("streaming newsletter upload timed out");
                    last_error = Some("Upload timed out".to_owned());
                    continue;
                }
            };
            let status = response.status_code;
            if (200..300).contains(&status) {
                return parse_newsletter_upload_response(
                    status,
                    &response.body,
                    file_sha256,
                    file_length,
                );
            }
            if matches!(status, 429 | 507) {
                return Err(format!("Upload failed with HTTP {status}"));
            }
            if matches!(status, 401 | 403) {
                if attempt == 0 {
                    retry_with_fresh_auth = true;
                    break;
                }
                return Err(format!("Upload failed with HTTP {status}"));
            }
            last_error = Some(format!("Upload failed with HTTP {status}"));
        }
        if !retry_with_fresh_auth {
            break;
        }
    }
    Err(last_error.unwrap_or_else(|| "Upload failed".to_owned()))
}
