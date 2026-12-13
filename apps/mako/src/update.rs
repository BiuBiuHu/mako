//! Host-only distribution client. Credentials never enter SDK/runtime/config/session.
use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use reqwest::{Client, Url};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{path::Path, time::Duration};

const REPOSITORY: &str = "BiuBiuHu/mako";
const API: &str = "https://api.github.com";
const TARGET: &str = env!("MAKO_TARGET");
const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[derive(Args)]
pub struct Options {
    /// 只检查版本，不下载或改写程序
    #[arg(long)]
    pub check: bool,
    /// 固定版本，如 0.4.0；省略时选择最新正式版
    #[arg(long = "version")]
    pub version: Option<String>,
    /// 允许重装当前版本或回滚到较旧正式版本
    #[arg(long)]
    pub force: bool,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    url: String,
    size: u64,
}

struct Updater {
    client: Client,
    api: Url,
    token: Option<String>,
}

impl Updater {
    fn new(api: &str, token: Option<String>) -> Result<Self> {
        let api = Url::parse(api)?;
        Ok(Self {
            client: Client::builder()
                .https_only(api.scheme() == "https")
                .user_agent(concat!("mako/", env!("CARGO_PKG_VERSION")))
                .timeout(Duration::from_secs(120))
                .connect_timeout(Duration::from_secs(15))
                .build()?,
            api,
            token,
        })
    }
    async fn get(&self, url: Url, binary: bool, limit: usize) -> Result<Vec<u8>> {
        // Only the fixed API origin may receive our authorization header. reqwest strips
        // Authorization on cross-origin redirects to GitHub's signed asset storage.
        ensure!(
            url.origin() == self.api.origin(),
            "下载地址不属于 GitHub API"
        );
        let mut request = self.client.get(url).header(
            "Accept",
            if binary {
                "application/octet-stream"
            } else {
                "application/vnd.github+json"
            },
        );
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }
        let mut response = request
            .send()
            .await
            .context("无法连接 GitHub，请检查网络后重试")?;
        match response.status().as_u16() {
            200 => {}
            401 | 403 | 404 => bail!(
                "GitHub 拒绝访问或版本不存在。私有仓库需要 Contents:read 权限；设置 GH_TOKEN 或先 gh auth login（不保存令牌）"
            ),
            _ => bail!("GitHub 下载失败（HTTP {}）", response.status().as_u16()),
        }
        ensure!(
            response.content_length().unwrap_or(0) <= limit as u64,
            "下载文件过大"
        );
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await.context("GitHub 下载中断")? {
            ensure!(
                data.len().saturating_add(chunk.len()) <= limit,
                "下载文件过大"
            );
            data.extend_from_slice(&chunk);
        }
        Ok(data)
    }
    async fn release(&self, version: Option<&str>) -> Result<Release> {
        let route = match version {
            Some(value) => format!("tags/v{}", stable_version(value)?),
            None => "latest".into(),
        };
        let url = self
            .api
            .join(&format!("/repos/{REPOSITORY}/releases/{route}"))?;
        let release: Release = serde_json::from_slice(&self.get(url, false, 4_000_000).await?)
            .context("GitHub 返回了无效的发布元数据")?;
        ensure!(
            !release.draft && !release.prerelease,
            "只支持已发布的正式版本"
        );
        let actual = stable_version(&release.tag_name)?;
        if let Some(expected) = version {
            ensure!(
                actual == stable_version(expected)?,
                "GitHub 返回的版本与指定版本不符"
            );
        }
        Ok(release)
    }
    async fn asset(&self, release: &Release, name: &str, limit: usize) -> Result<Vec<u8>> {
        let matches: Vec<_> = release.assets.iter().filter(|a| a.name == name).collect();
        ensure!(
            matches.len() == 1,
            "版本缺少或重复提供 {name}，未修改当前程序"
        );
        let asset = matches[0];
        ensure!(asset.size <= limit as u64, "发布包过大");
        let data = self.get(Url::parse(&asset.url)?, true, limit).await?;
        ensure!(data.len() as u64 == asset.size, "下载长度与发布记录不符");
        Ok(data)
    }
    async fn verified_binary(&self, release: &Release, target: &str) -> Result<Vec<u8>> {
        let name = binary_name(target);
        let checksums = self.asset(release, "SHA256SUMS", 100_000).await?;
        let expected = checksum(std::str::from_utf8(&checksums)?, &name)?;
        let data = self.asset(release, &name, 100_000_000).await?;
        ensure!(
            format!("{:x}", Sha256::digest(&data)) == expected,
            "SHA-256 校验失败，未修改当前程序"
        );
        Ok(data)
    }
}

fn stable_version(value: &str) -> Result<Version> {
    let version = Version::parse(value.strip_prefix('v').unwrap_or(value))
        .context("版本须为 MAJOR.MINOR.PATCH，例如 0.4.0")?;
    ensure!(
        version.pre.is_empty() && version.build.is_empty(),
        "只支持正式版本"
    );
    Ok(version)
}
fn binary_name(target: &str) -> String {
    format!(
        "mako-{target}{}",
        if target.contains("windows") {
            ".exe"
        } else {
            ".bin"
        }
    )
}
fn checksum(text: &str, name: &str) -> Result<String> {
    let matches: Vec<_> = text
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let hash = parts.next()?;
            let file = parts.next()?.trim_start_matches('*');
            (file == name && parts.next().is_none()).then_some(hash)
        })
        .collect();
    ensure!(matches.len() == 1, "SHA256SUMS 缺少或重复包含当前平台");
    let hash = matches[0];
    ensure!(
        hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
        "无效的 SHA-256"
    );
    Ok(hash.to_ascii_lowercase())
}
fn token() -> Option<String> {
    for name in ["GH_TOKEN", "GITHUB_TOKEN"] {
        if let Ok(value) = std::env::var(name) {
            if !value.trim().is_empty() {
                return Some(value);
            }
        }
    }
    let output = std::process::Command::new("gh")
        .args(["auth", "token", "--hostname", "github.com"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (!value.is_empty()).then_some(value)
}

#[cfg(target_os = "macos")]
fn verify_signer(path: &Path) -> Result<()> {
    let result = std::process::Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict"])
        .arg(format!(
            "-R={}",
            include_str!("../../../scripts/mako.requirement").trim()
        ))
        .arg(path)
        .output()
        .context("无法检查开发者签名")?;
    ensure!(
        result.status.success(),
        "Mako 开发者签名验证失败，未运行下载的程序"
    );
    Ok(())
}

fn write_candidate(path: &Path, data: &[u8], version: &Version, explicit_pin: bool) -> Result<()> {
    std::fs::write(path, data)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(target_os = "macos")]
    {
        let legacy = explicit_pin && {
            let pin = format!("{:x}  {version}", Sha256::digest(data));
            include_str!("../../../scripts/legacy-macos.sha256")
                .lines()
                .any(|line| line == pin)
        };
        if legacy {
            eprintln!("已核对历史版本的固定摘要，旧版无 Developer ID 签名。");
        } else {
            verify_signer(path)?;
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = explicit_pin;
    let result = std::process::Command::new(path)
        .arg("--version")
        .output()
        .context("新版本无法在当前系统启动，未修改程序")?;
    ensure!(
        result.status.success()
            && String::from_utf8_lossy(&result.stdout).trim() == format!("mako {version}"),
        "新程序版本不符或无法运行，未修改当前程序"
    );
    Ok(())
}

pub async fn run(options: Options) -> Result<()> {
    let updater = Updater::new(API, token())?;
    let release = updater.release(options.version.as_deref()).await?;
    let next = stable_version(&release.tag_name)?;
    let current = stable_version(CURRENT)?;
    println!("当前 {current} → 发布 {next}（{TARGET}）");
    if options.check {
        return Ok(());
    }
    if next <= current && !options.force {
        ensure!(next == current, "回滚需要显式使用 --force");
        println!("已是当前版本；重装可使用 --force");
        return Ok(());
    }
    let data = updater.verified_binary(&release, TARGET).await?;
    let temporary = tempfile::tempdir()?;
    let candidate = temporary
        .path()
        .join(if cfg!(windows) { "mako.exe" } else { "mako" });
    write_candidate(
        &candidate,
        &data,
        &next,
        options.force && options.version.is_some(),
    )?;
    self_replace::self_replace(candidate)
        .context("无法替换程序。请确认安装目录可写，或用安装脚本指定用户目录")?;
    println!("已安装 {next}。会话、模型配置和系统凭证保持不变。");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pins_and_checksums_are_strict() {
        assert!(stable_version("v0.4.0").is_ok());
        for value in ["../latest", "1.0.0-rc.1", "1.0.0+build", "latest"] {
            assert!(stable_version(value).is_err());
        }
        let hash = "a".repeat(64);
        assert_eq!(checksum(&format!("{hash}  app\n"), "app").unwrap(), hash);
        assert!(checksum(&format!("{hash}  app\n{hash}  app"), "app").is_err());
        assert!(checksum("oops  app", "app").is_err());
        assert!(checksum(&format!("{hash}  app-extra"), "app").is_err());
    }
    async fn server(replies: Vec<(u16, Vec<u8>)>) -> (String, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            for (status, body) in replies {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut bytes = vec![0; 8192];
                let size = socket.read(&mut bytes).await.unwrap();
                assert!(String::from_utf8_lossy(&bytes[..size]).contains("Bearer fixture-token"));
                let header = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                socket.write_all(header.as_bytes()).await.unwrap();
                socket.write_all(&body).await.unwrap();
            }
        });
        (url, task)
    }
    #[tokio::test]
    async fn api_download_checks_hash_size_auth_and_origin() {
        let binary = b"verified binary".to_vec();
        let name = binary_name(TARGET);
        let sum = format!("{:x}  {name}\n", Sha256::digest(&binary)).into_bytes();
        for corrupt in [false, true] {
            let (url, task) = server(vec![
                (200, sum.clone()),
                (
                    200,
                    if corrupt {
                        b"corrupt binary!".to_vec()
                    } else {
                        binary.clone()
                    },
                ),
            ])
            .await;
            let release = Release {
                tag_name: "v0.4.0".into(),
                draft: false,
                prerelease: false,
                assets: vec![
                    Asset {
                        name: "SHA256SUMS".into(),
                        url: format!("{url}/sum"),
                        size: sum.len() as u64,
                    },
                    Asset {
                        name: name.clone(),
                        url: format!("{url}/binary"),
                        size: if corrupt { 14 } else { binary.len() as u64 },
                    },
                ],
            };
            let updater = Updater::new(&url, Some("fixture-token".into())).unwrap();
            let result = updater.verified_binary(&release, TARGET).await;
            assert_eq!(result.is_ok(), !corrupt);
            if let Ok(data) = result {
                assert_eq!(data, binary);
            }
            assert!(
                updater
                    .asset(&release, "missing-platform", 100)
                    .await
                    .is_err()
            );
            assert!(
                updater
                    .get(
                        Url::parse("http://example.invalid/leak").unwrap(),
                        true,
                        100
                    )
                    .await
                    .is_err()
            );
            task.await.unwrap();
        }
        let (url, task) = server(vec![(404, b"private".to_vec())]).await;
        let updater = Updater::new(&url, Some("fixture-token".into())).unwrap();
        let error = updater.release(None).await.err().unwrap().to_string();
        assert!(error.contains("Contents:read"));
        assert!(!error.contains("fixture-token"));
        task.await.unwrap();
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn untrusted_candidate_is_never_executed() {
    let temp = tempfile::tempdir().unwrap();
    let marker = temp.path().join("unexpected");
    let script = format!(
        "#!/bin/sh\ntouch '{}'\necho 'mako 0.6.0'\n",
        marker.display()
    );
    let error = write_candidate(
        &temp.path().join("mako"),
        script.as_bytes(),
        &Version::new(0, 6, 0),
        false,
    )
    .unwrap_err();
    assert!(error.to_string().contains("开发者签名"));
    assert!(
        write_candidate(
            &temp.path().join("legacy"),
            script.as_bytes(),
            &Version::new(0, 5, 1),
            true
        )
        .is_err()
    );
    assert!(!marker.exists());
}
