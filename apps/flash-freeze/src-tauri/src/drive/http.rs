//! Google Drive v3 over HTTPS, adapted from Permafrost. Every metadata call
//! retries transient failures (rate limits, 5xx, network) with exponential
//! backoff and jitter. Uploads are resumable: the session URI is kept by the
//! caller, so an upload continues from where the server stopped even after the
//! app restarts. Docs: https://developers.google.com/workspace/drive/api/guides/manage-uploads

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use rand::Rng;
use reqwest::{RequestBuilder, Response};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

use super::auth::Auth;
use super::*;
use crate::error::{Error, Result};

const API: &str = "https://www.googleapis.com/drive/v3";
const UPLOAD: &str = "https://www.googleapis.com/upload/drive/v3";
const FILE_FIELDS: &str = "id,name,parents,mimeType,md5Checksum,size,createdTime,modifiedTime,trashed,\
appProperties,description,webViewLink,capabilities(canTrash,canEdit),lastModifyingUser(displayName,emailAddress)";
/// Largest resumable chunk. Drive requires multiples of 256 KiB except the last.
const MAX_CHUNK: u64 = 8 * 1024 * 1024;
const CHUNK_UNIT: u64 = 256 * 1024;
/// Each chunk body is streamed from disk in pieces this big, so memory stays flat
/// and the bandwidth limit and stop flag act quickly.
const PIECE: usize = 256 * 1024;
const MAX_ATTEMPTS: u32 = 5;

pub struct HttpDrive {
    http: reqwest::Client,
    upload_http: reqwest::Client,
    auth: Arc<Auth>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ApiCapabilities {
    #[serde(default)]
    can_trash: bool,
    #[serde(default)]
    can_edit: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiFile {
    id: String,
    name: String,
    #[serde(default)]
    parents: Vec<String>,
    mime_type: String,
    md5_checksum: Option<String>,
    size: Option<String>,
    #[serde(default)]
    created_time: String,
    #[serde(default)]
    modified_time: String,
    #[serde(default)]
    trashed: bool,
    #[serde(default)]
    app_properties: std::collections::BTreeMap<String, String>,
    description: Option<String>,
    web_view_link: Option<String>,
    #[serde(default)]
    capabilities: ApiCapabilities,
    last_modifying_user: Option<ApiUser>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiUser {
    display_name: Option<String>,
    email_address: Option<String>,
}

impl From<ApiFile> for RemoteFile {
    fn from(f: ApiFile) -> Self {
        let (name, email) = match f.last_modifying_user {
            Some(u) => (u.display_name.filter(|n| !n.is_empty()), u.email_address),
            None => (None, None),
        };
        RemoteFile {
            id: f.id,
            name: f.name,
            parent: f.parents.into_iter().next(),
            mime_type: f.mime_type,
            md5: f.md5_checksum,
            size: f.size.and_then(|s| s.parse().ok()),
            created_time: f.created_time,
            modified_time: f.modified_time,
            trashed: f.trashed,
            app_properties: f.app_properties,
            description: f.description,
            can_trash: f.capabilities.can_trash,
            can_edit: f.capabilities.can_edit,
            last_modifier_name: name,
            last_modifier_email: email,
            web_view_link: f.web_view_link,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiFileList {
    #[serde(default)]
    files: Vec<ApiFile>,
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiChange {
    file_id: Option<String>,
    #[serde(default)]
    removed: bool,
    file: Option<ApiFile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiChangeList {
    #[serde(default)]
    changes: Vec<ApiChange>,
    next_page_token: Option<String>,
    new_start_page_token: Option<String>,
}

/// Without a response timeout, one stalled connection hangs forever.
/// `read_timeout` is per read, so it never cuts off a download that is making
/// progress. Idle pooled connections are dropped quickly so a dead one isn't reused.
fn api_client(read_timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(read_timeout)
        .pool_idle_timeout(Duration::from_secs(20))
        .tcp_keepalive(Duration::from_secs(30))
        .build()
        .expect("http client")
}

/// Chunk size for an upload: 8 MiB, or about 10 seconds of data under a
/// bandwidth limit so a slow chunk still answers well within the timeout.
fn chunk_size(rate: u64) -> u64 {
    if rate == 0 {
        return MAX_CHUNK;
    }
    let ten_secs = (rate * 10 / CHUNK_UNIT).max(1) * CHUNK_UNIT;
    ten_secs.min(MAX_CHUNK)
}

impl HttpDrive {
    pub fn new(auth: Arc<Auth>) -> Self {
        Self { http: api_client(Duration::from_secs(30)), upload_http: api_client(Duration::from_secs(120)), auth }
    }

    /// Send a request built by `build`, retrying transient failures.
    async fn send(&self, build: impl Fn(&reqwest::Client) -> RequestBuilder) -> Result<Response> {
        let mut attempt = 0;
        let mut refreshed = false;
        loop {
            attempt += 1;
            let token = self.auth.access_token().await?;
            let err = match build(&self.http).bearer_auth(token).send().await {
                Ok(resp) if resp.status().is_success() => return Ok(resp),
                Ok(resp) if resp.status().as_u16() == 401 && !refreshed => {
                    // Access token rejected: get a fresh one and try once more.
                    refreshed = true;
                    self.auth.invalidate().await;
                    continue;
                }
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    let body = resp.text().await.unwrap_or_default();
                    Error::Drive { status, message: api_message(&body) }
                }
                Err(e) => Error::from(e),
            };
            if !err.is_transient() || attempt >= MAX_ATTEMPTS {
                return Err(err);
            }
            let backoff = 500u64 * 2u64.pow(attempt - 1);
            let jitter = rand::thread_rng().gen_range(0..1000);
            tracing::warn!(%err, attempt, "retrying Drive request");
            tokio::time::sleep(Duration::from_millis(backoff + jitter)).await;
        }
    }

    async fn json<T: serde::de::DeserializeOwned>(&self, build: impl Fn(&reqwest::Client) -> RequestBuilder) -> Result<T> {
        Ok(self.send(build).await?.json().await?)
    }

    /// Turn a response to an upload request into an `UploadStatus`.
    async fn upload_status(resp: Response) -> Result<UploadStatus> {
        let status = resp.status().as_u16();
        match status {
            200 | 201 => {
                let f: ApiFile = resp.json().await?;
                Ok(UploadStatus::Done(Box::new(f.into())))
            }
            308 => Ok(UploadStatus::Partial(next_offset(&resp))),
            // The session expired or the server dropped it: restart from byte 0.
            404 | 410 => Ok(UploadStatus::Expired),
            _ => {
                let body = resp.text().await.unwrap_or_default();
                let err = Error::Drive { status, message: api_message(&body) };
                // Google: "For any 4xx errors (including 403) during a resumable upload,
                // restart the upload". Rate limits are retried on the same session instead.
                if (400..500).contains(&status) && status != 429 && status != 401 && !err.is_transient() {
                    tracing::warn!(%err, "upload session rejected; starting a new one");
                    return Ok(UploadStatus::Expired);
                }
                Err(err)
            }
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, Deserialize)]
pub struct SharedDrive {
    pub id: String,
    pub name: String,
}

/// A folder in the picker.
#[derive(Debug, Clone, serde::Serialize, Deserialize)]
pub struct BrowseFolder {
    pub id: String,
    pub name: String,
}

impl HttpDrive {
    /// Every shared drive the signed-in user is a member of.
    pub async fn list_shared_drives(&self) -> Result<Vec<SharedDrive>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Page {
            #[serde(default)]
            drives: Vec<SharedDrive>,
            next_page_token: Option<String>,
        }
        let mut out = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let page: Page = self
                .json(|c| {
                    let mut q = vec![("pageSize", "100"), ("fields", "nextPageToken,drives(id,name)")];
                    if let Some(t) = &token {
                        q.push(("pageToken", t.as_str()));
                    }
                    c.get(format!("{API}/drives")).query(&q)
                })
                .await?;
            out.extend(page.drives);
            match page.next_page_token {
                Some(t) => token = Some(t),
                None => break,
            }
        }
        out.sort_by_key(|d| d.name.to_lowercase());
        Ok(out)
    }

    async fn folder_query(&self, q: &str, extra: &[(&str, &str)]) -> Result<Vec<BrowseFolder>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Page {
            #[serde(default)]
            files: Vec<BrowseFolder>,
            next_page_token: Option<String>,
        }
        let mut out = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let page: Page = self
                .json(|c| {
                    let mut params = vec![
                        ("supportsAllDrives", "true"),
                        ("includeItemsFromAllDrives", "true"),
                        ("pageSize", "200"),
                        ("q", q),
                        ("orderBy", "name_natural"),
                        ("fields", "nextPageToken,files(id,name)"),
                    ];
                    params.extend_from_slice(extra);
                    if let Some(t) = &token {
                        params.push(("pageToken", t.as_str()));
                    }
                    c.get(format!("{API}/files")).query(&params)
                })
                .await?;
            out.extend(page.files);
            match page.next_page_token {
                Some(t) => token = Some(t),
                None => break,
            }
        }
        Ok(out)
    }

    /// Folders directly inside `parent` (any folder id, `root` for My Drive).
    pub async fn child_folders(&self, parent: &str) -> Result<Vec<BrowseFolder>> {
        let q = format!("'{}' in parents and mimeType = '{FOLDER_MIME}' and trashed = false", escape_q(parent));
        self.folder_query(&q, &[("corpora", "allDrives")]).await
    }

    /// Folders other people shared with you.
    pub async fn shared_with_me_folders(&self) -> Result<Vec<BrowseFolder>> {
        let q = format!("sharedWithMe = true and mimeType = '{FOLDER_MIME}' and trashed = false");
        self.folder_query(&q, &[("corpora", "user")]).await
    }
}

/// Keep the shared drive as the listing scope only if the user can see the
/// drive. Asking about a drive you're not a member of gives 404 (or 403).
fn scope_after_probe(drive_id: String, status: u16) -> Option<String> {
    if matches!(status, 403 | 404) {
        None
    } else {
        Some(drive_id)
    }
}

/// Escape a value placed inside single quotes in a Drive `q` expression.
fn escape_q(v: &str) -> String {
    v.replace('\\', "\\\\").replace('\'', "\\'")
}

/// From a 308 response's `Range: bytes=0-N` header, the next byte to send.
/// No Range header means the server has no bytes yet.
fn next_offset(r: &Response) -> u64 {
    r.headers().get("range").and_then(|v| v.to_str().ok()).and_then(parse_range_end).map_or(0, |end| end + 1)
}

fn parse_range_end(range: &str) -> Option<u64> {
    range.rsplit('-').next()?.trim().parse().ok()
}

fn api_message(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| {
            let e = &v["error"];
            let reason = e["errors"][0]["reason"].as_str().unwrap_or("");
            e["message"].as_str().map(|m| format!("{m} ({reason})"))
        })
        .unwrap_or_else(|| body.chars().take(300).collect())
}

fn list_params<'a>(scope: Option<&'a str>, params: &mut Vec<(&'a str, &'a str)>) {
    match scope {
        Some(d) => {
            params.push(("corpora", "drive"));
            params.push(("driveId", d));
        }
        None => params.push(("corpora", "allDrives")),
    }
}

impl DriveApi for HttpDrive {
    async fn whoami(&self) -> Result<Account> {
        let v: Value = self.json(|c| c.get(format!("{API}/about")).query(&[("fields", "user(displayName,emailAddress)")])).await?;
        let email = v["user"]["emailAddress"].as_str().unwrap_or_default().to_string();
        let name = v["user"]["displayName"].as_str().filter(|n| !n.is_empty()).map_or_else(|| email.clone(), str::to_string);
        Ok(Account { email, name })
    }

    async fn folder_info(&self, id: &str) -> Result<FolderInfo> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct F {
            id: String,
            name: String,
            mime_type: String,
            drive_id: Option<String>,
        }
        let f: F = self
            .json(|c| c.get(format!("{API}/files/{id}")).query(&[("supportsAllDrives", "true"), ("fields", "id,name,mimeType,driveId")]))
            .await?;
        let drive_id = match f.drive_id {
            Some(d) => match self.send(|c| c.get(format!("{API}/drives/{d}")).query(&[("fields", "id")])).await {
                Ok(_) => Some(d),
                Err(Error::Drive { status, .. }) => scope_after_probe(d, status),
                Err(e) => return Err(e),
            },
            None => None,
        };
        Ok(FolderInfo { is_folder: f.mime_type == FOLDER_MIME, id: f.id, name: f.name, drive_id })
    }

    async fn list_children(&self, scope: Option<&str>, parents: &[String], page_token: Option<&str>) -> Result<FilePage> {
        if parents.is_empty() {
            return Ok(FilePage { files: vec![], next_page_token: None });
        }
        let fields = format!("nextPageToken,files({FILE_FIELDS})");
        let any_parent = parents.iter().map(|p| format!("'{}' in parents", escape_q(p))).collect::<Vec<_>>().join(" or ");
        let q = format!("trashed = false and ({any_parent})");
        let list: ApiFileList = self
            .json(|c| {
                let mut params = vec![
                    ("includeItemsFromAllDrives", "true"),
                    ("supportsAllDrives", "true"),
                    ("pageSize", "1000"),
                    ("q", q.as_str()),
                    ("fields", fields.as_str()),
                ];
                list_params(scope, &mut params);
                if let Some(t) = page_token {
                    params.push(("pageToken", t));
                }
                c.get(format!("{API}/files")).query(&params)
            })
            .await?;
        Ok(FilePage { files: list.files.into_iter().map(Into::into).collect(), next_page_token: list.next_page_token })
    }

    async fn start_page_token(&self, scope: Option<&str>) -> Result<String> {
        let v: Value = self
            .json(|c| {
                let mut q = vec![("supportsAllDrives", "true")];
                if let Some(d) = scope {
                    q.push(("driveId", d));
                }
                c.get(format!("{API}/changes/startPageToken")).query(&q)
            })
            .await?;
        v["startPageToken"].as_str().map(String::from).ok_or_else(|| Error::Drive { status: 0, message: "missing startPageToken".into() })
    }

    async fn list_changes(&self, scope: Option<&str>, page_token: &str) -> Result<ChangePage> {
        let fields = format!("nextPageToken,newStartPageToken,changes(fileId,removed,file({FILE_FIELDS}))");
        let list: ApiChangeList = self
            .json(|c| {
                let mut q = vec![
                    ("pageToken", page_token),
                    ("includeItemsFromAllDrives", "true"),
                    ("supportsAllDrives", "true"),
                    ("pageSize", "1000"),
                    ("fields", fields.as_str()),
                ];
                if let Some(d) = scope {
                    q.push(("driveId", d));
                }
                c.get(format!("{API}/changes")).query(&q)
            })
            .await?;
        Ok(ChangePage {
            changes: list
                .changes
                .into_iter()
                .filter_map(|c| {
                    let file: Option<RemoteFile> = c.file.map(Into::into);
                    let file_id = c.file_id.or_else(|| file.as_ref().map(|f| f.id.clone()))?;
                    let removed = c.removed || file.as_ref().is_some_and(|f| f.trashed);
                    Some(Change { file_id, removed, file })
                })
                .collect(),
            next_page_token: list.next_page_token,
            new_start_page_token: list.new_start_page_token,
        })
    }

    async fn get_file(&self, file_id: &str) -> Result<RemoteFile> {
        let f: ApiFile =
            self.json(|c| c.get(format!("{API}/files/{file_id}")).query(&[("supportsAllDrives", "true"), ("fields", FILE_FIELDS)])).await?;
        Ok(f.into())
    }

    async fn find_by_property(&self, scope: Option<&str>, key: &str, value: &str) -> Result<Vec<RemoteFile>> {
        let q = format!("trashed = false and appProperties has {{ key='{}' and value='{}' }}", escape_q(key), escape_q(value));
        let fields = format!("files({FILE_FIELDS})");
        let list: ApiFileList = self
            .json(|c| {
                let mut params = vec![
                    ("includeItemsFromAllDrives", "true"),
                    ("supportsAllDrives", "true"),
                    ("pageSize", "100"),
                    ("q", q.as_str()),
                    ("fields", fields.as_str()),
                ];
                list_params(scope, &mut params);
                c.get(format!("{API}/files")).query(&params)
            })
            .await?;
        Ok(list.files.into_iter().map(Into::into).collect())
    }

    async fn download_file(&self, file_id: &str, dest: &Path) -> Result<()> {
        let url = format!("{API}/files/{file_id}?alt=media&supportsAllDrives=true");
        let resp = self.send(|c| c.get(&url)).await?;
        let mut out = tokio::fs::File::create(dest).await?;
        let mut body = resp.bytes_stream();
        while let Some(chunk) = body.next().await {
            out.write_all(&chunk?).await?;
        }
        out.sync_all().await?;
        Ok(())
    }

    async fn create_folder(&self, parent_id: &str, name: &str) -> Result<RemoteFile> {
        let body = json!({ "name": name, "parents": [parent_id], "mimeType": FOLDER_MIME });
        let f: ApiFile = self
            .json(|c| c.post(format!("{API}/files")).query(&[("supportsAllDrives", "true"), ("fields", FILE_FIELDS)]).json(&body))
            .await?;
        Ok(f.into())
    }

    async fn create_text_file(&self, parent_id: &str, name: &str, text: &str) -> Result<RemoteFile> {
        const BOUNDARY: &str = "ff-8c1d5e0a7b3f4a29";
        let meta = json!({ "name": name, "parents": [parent_id], "mimeType": "text/plain" });
        let body = format!(
            "--{BOUNDARY}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{meta}\r\n\
             --{BOUNDARY}\r\nContent-Type: text/plain; charset=UTF-8\r\n\r\n{text}\r\n--{BOUNDARY}--"
        );
        let f: ApiFile = self
            .json(|c| {
                c.post(format!("{UPLOAD}/files"))
                    .query(&[("uploadType", "multipart"), ("supportsAllDrives", "true"), ("fields", FILE_FIELDS)])
                    .header("Content-Type", format!("multipart/related; boundary={BOUNDARY}"))
                    .body(body.clone())
            })
            .await?;
        Ok(f.into())
    }

    async fn update_text_file(&self, file_id: &str, text: &str) -> Result<RemoteFile> {
        let f: ApiFile = self
            .json(|c| {
                c.patch(format!("{UPLOAD}/files/{file_id}"))
                    .query(&[("uploadType", "media"), ("supportsAllDrives", "true"), ("fields", FILE_FIELDS)])
                    .header("Content-Type", "text/plain; charset=UTF-8")
                    .body(text.to_string())
            })
            .await?;
        Ok(f.into())
    }

    async fn begin_upload(&self, meta: &NewFile, size: u64) -> Result<String> {
        let url = format!("{UPLOAD}/files?uploadType=resumable&supportsAllDrives=true&fields={FILE_FIELDS}");
        let mut body = json!({ "name": meta.name, "parents": [meta.parent_id], "appProperties": meta.app_properties });
        if let Some(d) = meta.description.as_ref().filter(|d| !d.is_empty()) {
            body["description"] = json!(d);
        }
        let resp = self
            .send(|c| {
                c.post(&url).header("X-Upload-Content-Type", "application/octet-stream").header("X-Upload-Content-Length", size).json(&body)
            })
            .await?;
        resp.headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
            .ok_or_else(|| Error::Drive { status: 0, message: "Drive gave no upload session".into() })
    }

    async fn query_upload(&self, session: &str, size: u64) -> Result<UploadStatus> {
        let token = self.auth.access_token().await?;
        let resp = self
            .upload_http
            .put(session)
            .bearer_auth(token)
            .header("Content-Range", format!("bytes */{size}"))
            .header("Content-Length", 0)
            .send()
            .await?;
        Self::upload_status(resp).await
    }

    async fn upload_from(&self, session: &str, src: &Path, size: u64, offset: u64, ctl: &UploadCtl) -> Result<UploadStatus> {
        if size == 0 {
            let token = self.auth.access_token().await?;
            let resp = self.upload_http.put(session).bearer_auth(token).header("Content-Range", "bytes */0").send().await?;
            return Self::upload_status(resp).await;
        }
        let mut offset = offset;
        loop {
            if ctl.stopped() {
                return Ok(UploadStatus::Partial(offset));
            }
            let rate = ctl.throttle.as_ref().map_or(0, |t| t.rate());
            let len = chunk_size(rate).min(size - offset);
            let body = chunk_body(src.to_path_buf(), offset, len, ctl.clone()).await?;
            let token = self.auth.access_token().await?;
            let sent = self
                .upload_http
                .put(session)
                .bearer_auth(token)
                .header("Content-Length", len)
                .header("Content-Range", format!("bytes {}-{}/{}", offset, offset + len - 1, size))
                .body(body)
                .send()
                .await;
            let resp = match sent {
                Ok(r) => r,
                Err(e) if ctl.stopped() => {
                    tracing::debug!(%e, "upload stopped part way through a chunk");
                    return self.query_upload(session, size).await;
                }
                Err(e) => return Err(e.into()),
            };
            match Self::upload_status(resp).await? {
                UploadStatus::Partial(next) => {
                    offset = next;
                    ctl.progress(offset);
                }
                done_or_expired => return Ok(done_or_expired),
            }
        }
    }

    async fn update_metadata(&self, file_id: &str, patch: MetadataPatch) -> Result<RemoteFile> {
        let mut body = serde_json::Map::new();
        if !patch.app_properties.is_empty() {
            let props = patch.app_properties.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
            body.insert("appProperties".into(), Value::Object(props));
        }
        if let Some(d) = &patch.description {
            body.insert("description".into(), json!(d));
        }
        let body = Value::Object(body);
        let f: ApiFile = self
            .json(|c| {
                c.patch(format!("{API}/files/{file_id}")).query(&[("supportsAllDrives", "true"), ("fields", FILE_FIELDS)]).json(&body)
            })
            .await?;
        Ok(f.into())
    }

    async fn trash_file(&self, file_id: &str) -> Result<()> {
        self.send(|c| {
            c.patch(format!("{API}/files/{file_id}"))
                .query(&[("supportsAllDrives", "true"), ("fields", "id,trashed")])
                .json(&json!({ "trashed": true }))
        })
        .await?;
        Ok(())
    }
}

/// A request body that streams `len` bytes of `src` from `offset`, in pieces,
/// waiting on the bandwidth limit and reporting progress as it goes. It ends
/// with an error if the stop flag is raised, which aborts the request.
async fn chunk_body(src: std::path::PathBuf, offset: u64, len: u64, ctl: UploadCtl) -> Result<reqwest::Body> {
    let mut file = tokio::fs::File::open(&src).await?;
    file.seek(std::io::SeekFrom::Start(offset)).await?;
    let stream = futures_util::stream::unfold((file, 0u64), move |(mut file, done)| {
        let ctl = ctl.clone();
        async move {
            if done >= len {
                return None;
            }
            if ctl.stopped() {
                return Some((Err(std::io::Error::other("upload stopped")), (file, len)));
            }
            let n = PIECE.min((len - done) as usize);
            if let Some(t) = &ctl.throttle {
                t.take(n).await;
            }
            let mut buf = vec![0u8; n];
            match file.read_exact(&mut buf).await {
                Ok(_) => {
                    ctl.progress(offset + done + n as u64);
                    Some((Ok(bytes::Bytes::from(buf)), (file, done + n as u64)))
                }
                Err(e) => Some((Err(e), (file, len))),
            }
        }
    });
    Ok(reqwest::Body::wrap_stream(stream))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server that accepts the connection and never answers must produce a
    /// timeout error, not a hang.
    #[tokio::test]
    async fn stalled_server_times_out() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (_sock, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
        let client = api_client(Duration::from_millis(300));
        let started = std::time::Instant::now();
        let err = client.get(&url).send().await.unwrap_err();
        assert!(err.is_timeout(), "{err}");
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(Error::from(err).is_transient(), "timeouts are retried");
    }

    #[test]
    fn scopes_to_the_drive_only_for_members() {
        assert_eq!(scope_after_probe("D".into(), 404), None);
        assert_eq!(scope_after_probe("D".into(), 403), None);
        assert_eq!(scope_after_probe("D".into(), 500), Some("D".into()));
    }

    #[test]
    fn chunks_are_multiples_of_256k() {
        assert_eq!(chunk_size(0), MAX_CHUNK);
        for rate in [1, 50_000, 100_000, 1_000_000, 100_000_000] {
            let c = chunk_size(rate);
            assert_eq!(c % CHUNK_UNIT, 0, "rate {rate}");
            assert!((CHUNK_UNIT..=MAX_CHUNK).contains(&c));
        }
    }

    #[test]
    fn reads_the_range_header() {
        assert_eq!(parse_range_end("bytes=0-42"), Some(42));
        assert_eq!(parse_range_end("bytes=0-8388607"), Some(8388607));
        assert_eq!(parse_range_end("garbage"), None);
    }

    #[test]
    fn reads_drive_error_messages() {
        let body = r#"{"error":{"errors":[{"reason":"userRateLimitExceeded"}],"message":"User Rate Limit Exceeded"}}"#;
        assert_eq!(api_message(body), "User Rate Limit Exceeded (userRateLimitExceeded)");
        assert_eq!(api_message("plain"), "plain");
    }
}
