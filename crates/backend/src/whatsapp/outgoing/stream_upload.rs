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
