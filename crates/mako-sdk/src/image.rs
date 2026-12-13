//! Image attachments for vision models.
//! Design and rationale: docs/image-input/04-engineering/technical-design.md
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Per image. Base64 grows it to ~6.7 MB, under DashScope's 10 MB limit.
pub const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
pub const MAX_IMAGES_PER_MESSAGE: usize = 8;
/// Older images in a long conversation are replaced by text placeholders.
pub const MAX_IMAGES_PER_REQUEST: usize = 20;
/// Local estimate for compaction and `/context`; providers report the real count.
pub const IMAGE_TOKEN_ESTIMATE: usize = 1500;
/// Where saved sessions keep image bytes, relative to the workspace.
pub const IMAGE_DIR: &str = ".mako/images";

/// An image attached to a message. Sessions store this small reference; the
/// bytes live in a content-addressed file (`path`) or, for unsaved runs, only
/// in memory.
#[derive(Clone, Serialize, Deserialize)]
pub struct ImageRef {
    pub media_type: String,
    pub sha256: String,
    /// Display name (file name or "clipboard.png"); never used as a path.
    pub name: String,
    pub bytes: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    #[serde(skip)]
    data: Arc<OnceLock<Arc<[u8]>>>,
}

impl std::fmt::Debug for ImageRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageRef")
            .field("media_type", &self.media_type)
            .field("name", &self.name)
            .field("bytes", &self.bytes)
            .field("path", &self.path)
            .finish()
    }
}

impl PartialEq for ImageRef {
    fn eq(&self, other: &Self) -> bool {
        self.sha256 == other.sha256 && self.name == other.name
    }
}

/// Detect the format from magic bytes; extensions are not trusted.
pub fn sniff(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

fn extension(media_type: &str) -> &'static str {
    match media_type {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        _ => "webp",
    }
}

/// True for file names that look like supported images (used to recognize a
/// pasted or dragged path; the content is still sniffed when loading).
pub fn has_image_extension(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp"
        )
    })
}

fn hex(digest: &[u8]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

impl ImageRef {
    pub fn from_bytes(name: &str, bytes: Vec<u8>) -> Result<Self> {
        ensure!(!bytes.is_empty(), "图片为空");
        ensure!(
            bytes.len() <= MAX_IMAGE_BYTES,
            "图片 {name} 超过 {} MiB",
            MAX_IMAGE_BYTES / 1024 / 1024
        );
        let media_type = sniff(&bytes)
            .with_context(|| format!("{name} 不是支持的图片格式（PNG / JPEG / GIF / WebP）"))?;
        let name: String = name.chars().filter(|c| !c.is_control()).take(120).collect();
        let image = Self {
            media_type: media_type.into(),
            sha256: hex(&Sha256::digest(&bytes)),
            name: if name.is_empty() {
                "image".into()
            } else {
                name
            },
            bytes: bytes.len(),
            path: None,
            data: Arc::default(),
        };
        let _ = image.data.set(bytes.into());
        Ok(image)
    }

    /// Load a file the user chose (any location). The model's `view_image`
    /// tool goes through workspace path validation first.
    pub fn from_file(path: &Path) -> Result<Self> {
        let metadata =
            std::fs::metadata(path).with_context(|| format!("找不到图片 {}", path.display()))?;
        ensure!(metadata.is_file(), "{} 不是普通文件", path.display());
        ensure!(
            metadata.len() <= MAX_IMAGE_BYTES as u64,
            "图片 {} 超过 {} MiB",
            path.display(),
            MAX_IMAGE_BYTES / 1024 / 1024
        );
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .with_context(|| format!("无法读取 {}", path.display()))?
            .take(MAX_IMAGE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "image".into());
        Self::from_bytes(&name, bytes)
    }

    /// Copy the bytes to `<dir>/<sha256>.<ext>` (once per content) and point at it.
    pub fn persist(&mut self, dir: &Path) -> Result<()> {
        if self.path.is_some() {
            return Ok(());
        }
        let data = self.data.get().context("图片数据不在内存中")?.clone();
        std::fs::create_dir_all(dir).context("无法创建图片目录")?;
        let path = dir.join(format!("{}.{}", self.sha256, extension(&self.media_type)));
        if !path.is_file() {
            let mut temp = tempfile::NamedTempFile::new_in(dir)?;
            std::io::Write::write_all(&mut temp, &data)?;
            temp.persist(&path).context("无法保存图片")?;
        }
        self.path = Some(path);
        Ok(())
    }

    /// Bytes from memory or the stored file; the hash must still match.
    pub fn data(&self) -> Result<Arc<[u8]>> {
        if let Some(data) = self.data.get() {
            return Ok(data.clone());
        }
        let path = self.path.as_ref().context("图片数据不可用")?;
        let file = std::fs::File::open(path).context("图片文件不存在")?;
        let mut bytes = Vec::new();
        file.take(MAX_IMAGE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= MAX_IMAGE_BYTES, "图片文件过大");
        if hex(&Sha256::digest(&bytes)) != self.sha256 {
            bail!("图片文件内容已变化");
        }
        Ok(self.data.get_or_init(|| bytes.into()).clone())
    }

    pub fn data_url(&self) -> Result<String> {
        Ok(format!(
            "data:{};base64,{}",
            self.media_type,
            base64(&self.data()?)
        ))
    }

    /// Short human-readable label, e.g. `screenshot.png 120 KB`.
    pub fn label(&self) -> String {
        let size = if self.bytes >= 1024 * 1024 {
            format!("{:.1} MB", self.bytes as f64 / 1024.0 / 1024.0)
        } else {
            format!("{} KB", self.bytes.div_ceil(1024))
        };
        format!("{} {size}", self.name)
    }
}

pub const VIEW_IMAGE_TOOL: &str = "view_image";

/// Definition of the read-only `view_image` tool, offered to vision models.
pub fn view_image_definition() -> serde_json::Value {
    serde_json::json!({"type":"function","function":{
        "name": VIEW_IMAGE_TOOL,
        "description": "Look at an image file in the workspace (PNG, JPEG, GIF or WebP, up to 5 MiB), e.g. a screenshot, design mockup or chart. The image is shown to you in the next message.",
        "parameters": {"type":"object","properties":{"path":{"type":"string","description":"Image path relative to the workspace"}},"required":["path"],"additionalProperties":false}
    }})
}

/// Load an image for the model's `view_image` tool, applying the same path
/// rules as `read_file` (relative, no `..`, no symbolic links).
pub fn read_workspace_image(root: &Path, arguments: &str) -> Result<ImageRef> {
    let args: serde_json::Value = serde_json::from_str(arguments).context("参数不是 JSON")?;
    let path = args["path"].as_str().context("缺少 path")?;
    let resolved = crate::tools::resolve_in(root, path, false)?;
    ensure!(
        std::fs::symlink_metadata(&resolved)
            .with_context(|| format!("找不到 {path}"))?
            .is_file(),
        "{path} 不是普通文件"
    );
    let mut image = ImageRef::from_file(&resolved)?;
    image.name = path.chars().filter(|c| !c.is_control()).take(120).collect();
    Ok(image)
}

pub fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16
            | (*chunk.get(1).unwrap_or(&0) as u32) << 8
            | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Interpret pasted text (a dragged file or a copied path) as image paths.
/// Returns None unless every non-empty line names an existing image file.
pub fn pasted_image_paths(text: &str, cwd: &Path) -> Option<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let mut raw = line;
        for quote in ['\'', '"'] {
            if raw.len() >= 2 && raw.starts_with(quote) && raw.ends_with(quote) {
                raw = &raw[1..raw.len() - 1];
            }
        }
        let raw = raw.strip_prefix("file://").unwrap_or(raw);
        // Terminals escape spaces and parentheses when a file is dragged in.
        let mut unescaped = String::with_capacity(raw.len());
        let mut chars = raw.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\\' && !cfg!(windows) {
                if let Some(next) = chars.next() {
                    unescaped.push(next);
                }
            } else {
                unescaped.push(c);
            }
        }
        let unescaped = percent_decode(&unescaped);
        let path = PathBuf::from(&unescaped);
        let path = if path.is_absolute() {
            path
        } else {
            cwd.join(path)
        };
        if !has_image_extension(&path) || !path.is_file() {
            return None;
        }
        paths.push(path);
    }
    (!paths.is_empty() && paths.len() <= MAX_IMAGES_PER_MESSAGE).then_some(paths)
}

fn percent_decode(text: &str) -> String {
    if !text.contains('%') {
        return text.into();
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(value) = u8::from_str_radix(&text[i + 1..i + 3], 16) {
                out.push(value);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| text.into())
}

/// Read an image from the system clipboard via the platform's own tools,
/// which already produce PNG (no image codec dependency needed).
pub fn read_clipboard_image() -> Result<ImageRef> {
    let bytes = clipboard_png()?;
    ensure!(!bytes.is_empty(), "剪贴板里没有图片");
    ImageRef::from_bytes("clipboard.png", bytes)
}

fn run(program: &str, args: &[&str]) -> Result<Option<Vec<u8>>> {
    let output = match std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
    {
        Ok(output) => output,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    Ok(Some(if output.status.success() {
        output.stdout
    } else {
        Vec::new()
    }))
}

#[cfg(target_os = "macos")]
fn clipboard_png() -> Result<Vec<u8>> {
    let file = tempfile::Builder::new().suffix(".png").tempfile()?;
    let path = file.path().display().to_string().replace('"', "\\\"");
    let script = format!(
        "set f to open for access POSIX file \"{path}\" with write permission\n\
         try\n write (the clipboard as «class PNGf») to f\n close access f\n\
         on error\n close access f\n error \"no image\"\n end try"
    );
    run("osascript", &["-e", &script])?.context("找不到 osascript")?;
    Ok(std::fs::read(file.path()).unwrap_or_default())
}

#[cfg(windows)]
fn clipboard_png() -> Result<Vec<u8>> {
    let file = tempfile::Builder::new().suffix(".png").tempfile()?;
    let path = file.path().display().to_string().replace('\'', "''");
    let script = format!(
        "Add-Type -AssemblyName System.Windows.Forms; Add-Type -AssemblyName System.Drawing; \
         $i=[System.Windows.Forms.Clipboard]::GetImage(); if ($i -eq $null) {{ exit 1 }}; \
         $i.Save('{path}', [System.Drawing.Imaging.ImageFormat]::Png)"
    );
    run("powershell", &["-NoProfile", "-STA", "-Command", &script])?
        .context("找不到 PowerShell")?;
    Ok(std::fs::read(file.path()).unwrap_or_default())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn clipboard_png() -> Result<Vec<u8>> {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let attempts: [(&str, &[&str]); 2] = [
        ("wl-paste", &["--no-newline", "--type", "image/png"]),
        (
            "xclip",
            &["-selection", "clipboard", "-t", "image/png", "-o"],
        ),
    ];
    let mut found = false;
    for (program, args) in attempts {
        if (program == "wl-paste") != wayland {
            continue;
        }
        if let Some(bytes) = run(program, args)? {
            found = true;
            if !bytes.is_empty() {
                return Ok(bytes);
            }
        }
    }
    ensure!(
        found,
        "读取剪贴板图片需要安装 {}；也可以把图片文件拖进终端或用 /image 路径",
        if wayland { "wl-clipboard" } else { "xclip" }
    );
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) const PNG: &[u8] =
        b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89";

    #[test]
    fn sniffs_formats_by_content() {
        assert_eq!(sniff(PNG), Some("image/png"));
        assert_eq!(sniff(&[0xff, 0xd8, 0xff, 0xe0]), Some("image/jpeg"));
        assert_eq!(sniff(b"GIF89a...."), Some("image/gif"));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(sniff(b"not an image"), None);
        assert!(ImageRef::from_bytes("a.png", b"hello".to_vec()).is_err());
        assert!(ImageRef::from_bytes("a.png", vec![]).is_err());
    }

    #[test]
    fn rejects_oversized_images() {
        let mut big = PNG.to_vec();
        big.resize(MAX_IMAGE_BYTES + 1, 0);
        let error = ImageRef::from_bytes("big.png", big).unwrap_err();
        assert!(error.to_string().contains("超过"));
    }

    #[test]
    fn base64_matches_rfc4648() {
        for (input, expected) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(input.as_bytes()), expected);
        }
    }

    #[test]
    fn persists_by_content_and_detects_changed_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut image = ImageRef::from_bytes("shot.png", PNG.to_vec()).unwrap();
        image.persist(dir.path()).unwrap();
        let path = image.path.clone().unwrap();
        assert!(path.ends_with(format!("{}.png", image.sha256)));
        // A reloaded reference has no memory cache and reads the file.
        let json = serde_json::to_string(&image).unwrap();
        assert!(!json.contains("data"));
        let loaded: ImageRef = serde_json::from_str(&json).unwrap();
        assert!(
            loaded
                .data_url()
                .unwrap()
                .starts_with("data:image/png;base64,iVBORw0KGgo")
        );
        let reloaded: ImageRef = serde_json::from_str(&json).unwrap();
        std::fs::write(&path, b"\x89PNG\r\n\x1a\nchanged").unwrap();
        assert!(reloaded.data().is_err());
        std::fs::remove_file(&path).unwrap();
        let missing: ImageRef = serde_json::from_str(&json).unwrap();
        assert!(missing.data().is_err());
    }

    #[test]
    fn view_image_uses_workspace_path_rules() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("ui")).unwrap();
        std::fs::write(dir.path().join("ui/shot.png"), PNG).unwrap();
        std::fs::write(dir.path().join("notes.txt"), "text").unwrap();
        let image = read_workspace_image(dir.path(), r#"{"path":"ui/shot.png"}"#).unwrap();
        assert_eq!(image.name, "ui/shot.png");
        assert_eq!(image.media_type, "image/png");
        for bad in [
            r#"{"path":"../x.png"}"#,
            r#"{"path":"/etc/passwd"}"#,
            r#"{"path":"notes.txt"}"#,
            r#"{"path":"none.png"}"#,
            "{}",
        ] {
            assert!(read_workspace_image(dir.path(), bad).is_err(), "{bad}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.path().join("ui/shot.png"), dir.path().join("link.png"))
                .unwrap();
            assert!(read_workspace_image(dir.path(), r#"{"path":"link.png"}"#).is_err());
        }
    }

    #[test]
    fn recognizes_dragged_and_quoted_paths() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("my shot (1).png");
        std::fs::write(&file, PNG).unwrap();
        let shown = file.display().to_string();
        let escaped = shown
            .replace(' ', "\\ ")
            .replace('(', "\\(")
            .replace(')', "\\)");
        if !cfg!(windows) {
            assert_eq!(
                pasted_image_paths(&escaped, dir.path()),
                Some(vec![file.clone()])
            );
        }
        assert_eq!(
            pasted_image_paths(&format!("'{shown}'\n"), dir.path()),
            Some(vec![file.clone()])
        );
        assert_eq!(
            pasted_image_paths("my shot (1).png", dir.path()),
            Some(vec![file.clone()])
        );
        assert_eq!(
            pasted_image_paths(&format!("file://{}", shown.replace(' ', "%20")), dir.path()),
            Some(vec![file.clone()])
        );
        assert_eq!(pasted_image_paths("look at this", dir.path()), None);
        assert_eq!(
            pasted_image_paths(&format!("{shown}\nmore text"), dir.path()),
            None
        );
        assert_eq!(pasted_image_paths("missing.png", dir.path()), None);
    }
}
