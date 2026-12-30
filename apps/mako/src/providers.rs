//! `mako providers add`: save a custom provider in the user configuration and
//! its key in the system credential store. See docs/provider-add-command.
use std::{
    io::{IsTerminal, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Subcommand};
use crossterm::{
    cursor::MoveToColumn,
    event::{Event, KeyCode, KeyEventKind, KeyModifiers},
    execute,
    style::Print,
    terminal::{Clear, ClearType, disable_raw_mode, enable_raw_mode},
};
use mako_runtime::{CancellationToken, Cancelled};
use mako_sdk::config::{Config, ProviderConfig, user_config_path};
use tokio::io::AsyncReadExt;
use toml_edit::{DocumentMut, Item, Table};

use crate::secrets::{NativeStore, SecretStore};

const MAX_KEY_CHARS: usize = 4096;

#[derive(Subcommand)]
pub enum Action {
    /// 添加或修改供应商：写入用户配置，Key 存进系统凭证库
    Add(AddOptions),
}

#[derive(Args, Default)]
pub struct AddOptions {
    /// 供应商名字，只能用字母、数字、-、_、.
    name: String,
    /// API 地址，不含 /chat/completions 或 /v1/messages；新供应商必填
    #[arg(long, value_name = "URL")]
    base_url: Option<String>,
    /// 默认模型 ID；新供应商必填
    #[arg(long, value_name = "ID")]
    model: Option<String>,
    /// 接口协议；新供应商默认 openai
    #[arg(long, value_parser = ["openai", "anthropic"])]
    protocol: Option<String>,
    /// F2 里列出的模型 ID，用逗号分隔
    #[arg(long, value_name = "ID,ID", value_delimiter = ',')]
    models: Vec<String>,
    /// 模型上下文窗口（token）；不写按 128000 处理
    #[arg(long, value_name = "N")]
    context_window: Option<u32>,
    /// 读取 Key 的环境变量名（不是 Key 本身）；默认 MAKO_<名字>_API_KEY
    #[arg(long, value_name = "NAME")]
    api_key_env: Option<String>,
    /// 设为默认供应商
    #[arg(long)]
    default: bool,
    /// 修改已有供应商：只改这次给出的字段，其他内容保留
    #[arg(long)]
    update: bool,
    /// 从 stdin 读取 Key，供脚本使用；Key 不能写在参数里，否则会留在 shell 历史中
    #[arg(long, conflicts_with = "no_key")]
    key_stdin: bool,
    /// 不询问 Key
    #[arg(long)]
    no_key: bool,
}

/// The configuration file after the change, not yet written.
struct Plan {
    text: String,
    provider: ProviderConfig,
    /// A saved key cannot exist yet, or belongs to another address.
    endpoint_changed: bool,
    changed: bool,
}

pub async fn run(
    action: Action,
    config: Option<&Path>,
    shutdown: &CancellationToken,
) -> Result<()> {
    let Action::Add(options) = action;
    let path = match config {
        Some(path) => path.to_owned(),
        None => user_config_path().context("找不到用户主目录，请设置 MAKO_HOME 或使用 --config")?,
    };
    // Everything is validated before asking for the key, and nothing is
    // written until the key is in hand: cancelling the prompt changes nothing.
    let draft = plan(&read(&path)?, &options)?;
    let provider = &draft.provider;
    let env = &provider.api_key_env;
    let env_set = std::env::var(env).is_ok_and(|key| !key.trim().is_empty());
    let wants_key = !options.no_key
        && (draft.endpoint_changed || !draft.changed)
        && mako_sdk::magpie::gateway_key(provider).is_none();
    let key = if options.key_stdin {
        Some(read_key(shutdown).await?)
    } else if wants_key && !env_set && std::io::stdin().is_terminal() {
        prompt_key(shutdown).await?
    } else {
        None
    };
    // The file may have been edited while the prompt was open.
    let plan = plan(&read(&path)?, &options)?;
    if plan.changed {
        write(&path, &plan.text)?;
        println!("已写入配置：{}", path.display());
    }
    let start = match config {
        Some(path) => format!(
            "mako --config \"{}\" tui --provider {}",
            path.display(),
            options.name
        ),
        None => format!("mako tui --provider {}", options.name),
    };
    if let Some(key) = &key {
        NativeStore
            .save(&options.name, &plan.provider.base_url, key)
            .with_context(|| {
                format!(
                    "供应商配置有效，但 Key 没有保存。可以设置环境变量 {env}，或运行 {start} 后填写"
                )
            })?;
        println!("Key 已保存到系统凭证库");
        if env_set {
            println!("注意：环境变量 {env} 已设置，它优先于刚保存的 Key");
        }
    } else if env_set {
        println!("Key 使用已设置的环境变量 {env}");
    } else if wants_key || options.no_key {
        println!("还没有保存 Key：启动后按提示填写，或设置环境变量 {env}");
    }
    println!("开始使用：{start}");
    Ok(())
}

fn read(path: &Path) -> Result<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error).with_context(|| format!("无法读取配置 {}", path.display())),
    }
}

/// `my-api` → `MAKO_MY_API_API_KEY`. The prefix matters: a provider called
/// `openai` that points at a gateway must not pick up an existing
/// OPENAI_API_KEY and send it there.
fn default_key_env(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| match c {
            c if c.is_ascii_alphanumeric() => c.to_ascii_uppercase(),
            _ => '_',
        })
        .collect();
    format!("MAKO_{name}_API_KEY")
}

fn clean_base_url(url: &str) -> Result<String> {
    let url = url.trim().trim_end_matches('/');
    for suffix in ["/chat/completions", "/v1/messages"] {
        if let Some(base) = url.strip_suffix(suffix) {
            bail!("--base-url 不要包含接口路径 {suffix}，Mako 会自动补上；请改成 {base}");
        }
    }
    Ok(url.to_owned())
}

/// Compute the new file content. Pure, so every rule is testable without a
/// home directory or a credential store.
fn plan(original: &str, options: &AddOptions) -> Result<Plan> {
    let name = &options.name;
    let before = Config::from_toml(original).context("现有配置有错误，请先修正，未做任何修改")?;
    let existing = before.providers.get(name);
    let mut fields: Vec<(&str, toml::Value)> = Vec::new();
    match existing {
        Some(_) if !options.update => bail!(
            "供应商 {name} 已存在。要修改它请加 --update（只改这次给出的字段），否则换一个名字"
        ),
        None if options.update => bail!("供应商 {name} 不存在，添加时不要加 --update"),
        None => {
            let missing: Vec<_> = [
                ("--base-url", options.base_url.is_none()),
                ("--model", options.model.is_none()),
            ]
            .iter()
            .filter(|(_, missing)| *missing)
            .map(|(flag, _)| *flag)
            .collect();
            ensure!(
                missing.is_empty(),
                "添加新供应商还需要 {}",
                missing.join(" 和 ")
            );
        }
        Some(_) => {}
    }
    if let Some(protocol) = &options.protocol {
        fields.push(("protocol", protocol.clone().into()));
    }
    if let Some(url) = &options.base_url {
        fields.push(("base_url", clean_base_url(url)?.into()));
    }
    if let Some(model) = &options.model {
        fields.push(("model", model.trim().into()));
    }
    if !options.models.is_empty() {
        let models: Vec<_> = options.models.iter().map(|m| m.trim().to_owned()).collect();
        fields.push(("models", models.into()));
    }
    match &options.api_key_env {
        Some(env) => {
            // The likely mistake is passing the key itself; do not echo it.
            ensure!(
                env.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    && !env.starts_with(|c: char| c.is_ascii_digit())
                    && env.len() <= 128,
                "--api-key-env 要填环境变量的名字（字母、数字、下划线），不是 Key 本身"
            );
            fields.push(("api_key_env", env.clone().into()));
        }
        None if existing.is_none() => {
            fields.push(("api_key_env", default_key_env(name).into()));
        }
        None => {}
    }
    if let Some(window) = options.context_window {
        fields.push(("context_window", i64::from(window).into()));
    }

    let text = edit(original, name, &fields, options.default)?;
    let after = Config::from_toml(&text).context("参数无效，未做任何修改")?;
    let provider = after.select(name)?;
    let endpoint_changed = existing.is_none_or(|old| {
        old.base_url.trim_end_matches('/') != provider.base_url.trim_end_matches('/')
    });
    Ok(Plan {
        changed: text != original,
        endpoint_changed,
        provider,
        text,
    })
}

/// Apply `fields` to `[providers.<name>]`, keeping the user's comments, order
/// and formatting.
fn edit(
    original: &str,
    name: &str,
    fields: &[(&str, toml::Value)],
    default: bool,
) -> Result<String> {
    if fields.is_empty() && !default {
        return Ok(original.to_owned());
    }
    let mut doc: DocumentMut = original.parse().context("TOML 配置格式错误")?;
    // A file of comments only (the `mako init --user` template) is all
    // "trailing" text; keep it above what is added.
    let header = if doc.is_empty() {
        let header = doc.trailing().as_str().unwrap_or_default().to_owned();
        doc.set_trailing("");
        header
    } else {
        String::new()
    };
    let mut header = match header.trim_end() {
        "" => String::new(),
        text => format!("{text}\n\n"),
    };
    if default {
        let known = doc.contains_key("default_provider");
        set(doc.as_table_mut(), "default_provider", &name.into());
        if !known {
            if let Some(mut key) = doc.key_mut("default_provider") {
                key.leaf_decor_mut().set_prefix(std::mem::take(&mut header));
            }
        }
    }
    if !fields.is_empty() {
        let first = doc.is_empty();
        let providers = doc
            .entry("providers")
            .or_insert_with(|| {
                let mut table = Table::new();
                table.set_implicit(true);
                Item::Table(table)
            })
            .as_table_like_mut()
            .context("providers 必须是表")?;
        if !providers.contains_key(name) {
            let mut table = Table::new();
            let gap = if first { "" } else { "\n" };
            table.decor_mut().set_prefix(format!("{gap}{header}"));
            providers.insert(name, Item::Table(table));
        }
        let table = providers
            .get_mut(name)
            .and_then(Item::as_table_like_mut)
            .with_context(|| format!("providers.{name} 必须是表"))?;
        for (key, value) in fields {
            set(table, key, value);
        }
    }
    let mut text = doc.to_string();
    if original.contains("\r\n") {
        text = text.replace("\r\n", "\n").replace('\n', "\r\n");
    }

    // The file is hand-written and may use any TOML layout. Whatever the
    // editor did, the result must mean exactly "the old file plus these
    // fields"; otherwise leave it to the user.
    let mut expected: toml::Table = toml::from_str(original)?;
    if default {
        expected.insert("default_provider".into(), name.into());
    }
    if !fields.is_empty() {
        let empty = || toml::Value::Table(toml::Table::new());
        let table = expected
            .entry("providers")
            .or_insert_with(empty)
            .as_table_mut()
            .context("providers 必须是表")?
            .entry(name)
            .or_insert_with(empty)
            .as_table_mut()
            .with_context(|| format!("providers.{name} 必须是表"))?;
        for (key, value) in fields {
            table.insert((*key).into(), value.clone());
        }
    }
    ensure!(
        toml::from_str::<toml::Table>(&text).is_ok_and(|actual| actual == expected),
        "无法安全地自动修改这个配置文件，请手动编辑，未做任何修改"
    );
    Ok(text)
}

/// Set a value; an existing one keeps its surrounding whitespace and comment.
fn set(table: &mut dyn toml_edit::TableLike, key: &str, value: &toml::Value) {
    let mut value: toml_edit::Value = match value {
        toml::Value::Integer(number) => (*number).into(),
        toml::Value::Array(items) => items.iter().filter_map(|item| item.as_str()).collect(),
        other => other.as_str().unwrap_or_default().into(),
    };
    if let Some(old) = table.get_mut(key).and_then(Item::as_value_mut) {
        *value.decor_mut() = old.decor().clone();
        *old = value;
    } else {
        table.insert(key, Item::Value(value));
    }
}

/// Replace the file in one step, so a crash never leaves half a configuration.
fn write(path: &Path, text: &str) -> Result<()> {
    // Follow a symlink (dotfiles repositories) instead of replacing it.
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let failed = || format!("无法写入配置 {}", path.display());
    let dir = match target.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.to_owned(),
        _ => PathBuf::from("."),
    };
    std::fs::create_dir_all(&dir).with_context(failed)?;
    let mut file = tempfile::NamedTempFile::new_in(&dir).with_context(failed)?;
    file.write_all(text.as_bytes()).with_context(failed)?;
    if let Ok(metadata) = std::fs::metadata(&target) {
        file.as_file()
            .set_permissions(metadata.permissions())
            .with_context(failed)?;
    }
    file.as_file().sync_all().with_context(failed)?;
    file.persist(&target)
        .map_err(|error| error.error)
        .with_context(failed)?;
    Ok(())
}

/// Same rules as the TUI key page. Errors never contain the input.
fn clean_key(input: &str) -> Result<String> {
    // PowerShell may put a BOM in front of piped text and always ends it with CRLF.
    let key = input.trim_start_matches('\u{feff}').trim();
    ensure!(!key.is_empty(), "Key 为空");
    ensure!(
        key.len() <= MAX_KEY_CHARS,
        "Key 超过 {MAX_KEY_CHARS} 个字符"
    );
    ensure!(
        key.bytes().all(|b| (0x21..=0x7e).contains(&b)),
        "Key 不能含空格、换行或非 ASCII 字符"
    );
    Ok(key.to_owned())
}

async fn read_key(shutdown: &CancellationToken) -> Result<String> {
    ensure!(
        !std::io::stdin().is_terminal(),
        "--key-stdin 需要通过管道传入 Key；想手动输入请去掉这个参数"
    );
    let mut bytes = Vec::new();
    let mut stdin = tokio::io::stdin().take(4 * MAX_KEY_CHARS as u64);
    tokio::select! {
        _ = shutdown.cancelled() => return Err(Cancelled.into()),
        read = stdin.read_to_end(&mut bytes) => { read.context("无法从 stdin 读取 Key")?; },
    }
    clean_key(
        std::str::from_utf8(&bytes)
            .ok()
            .context("Key 不是 UTF-8 文本")?,
    )
}

struct RawMode;

impl Drop for RawMode {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        eprintln!();
    }
}

/// Ask for the key without echoing it. `None`: the user skipped.
async fn prompt_key(shutdown: &CancellationToken) -> Result<Option<String>> {
    eprintln!("粘贴 API Key 后按 Enter 保存到系统凭证库；直接按 Enter 跳过，Esc 取消。");
    loop {
        let input = read_hidden(shutdown).await?;
        if input.trim().is_empty() {
            return Ok(None);
        }
        match clean_key(&input) {
            Ok(key) => return Ok(Some(key)),
            Err(error) => eprintln!("{error}，请重新输入。"),
        }
    }
}

async fn read_hidden(shutdown: &CancellationToken) -> Result<String> {
    enable_raw_mode().context("无法隐藏输入；请改用 --key-stdin 或 --no-key")?;
    let _restore = RawMode;
    let mut input = String::new();
    loop {
        // Only the length is ever drawn. Pasted text arrives as one key event
        // per character, so draw once the queue is empty.
        let mask = "*".repeat(input.chars().count().min(24));
        execute!(
            std::io::stderr(),
            MoveToColumn(0),
            Clear(ClearType::UntilNewLine),
            Print(format!("API Key: {mask} ({})", input.chars().count()))
        )?;
        while !crossterm::event::poll(Duration::ZERO)? {
            if shutdown.is_cancelled() {
                return Err(Cancelled.into());
            }
            tokio::time::sleep(Duration::from_millis(16)).await;
        }
        while crossterm::event::poll(Duration::ZERO)? {
            let Event::Key(key) = crossterm::event::read()? else {
                continue;
            };
            if key.kind == KeyEventKind::Release {
                continue;
            }
            let control = key.modifiers.contains(KeyModifiers::CONTROL);
            match key.code {
                KeyCode::Enter => return Ok(input),
                KeyCode::Char('j') if control => return Ok(input),
                KeyCode::Esc => return Err(Cancelled.into()),
                KeyCode::Char('c' | 'd') if control => return Err(Cancelled.into()),
                KeyCode::Char('u') if control => input.clear(),
                KeyCode::Backspace => {
                    input.pop();
                }
                // One past the limit is enough for `clean_key` to reject it.
                KeyCode::Char(c) if !control && input.len() <= MAX_KEY_CHARS => input.push(c),
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add(name: &str) -> AddOptions {
        AddOptions {
            name: name.into(),
            base_url: Some("https://gw.example.com/v1/".into()),
            model: Some("m1".into()),
            ..Default::default()
        }
    }

    fn fails(original: &str, options: &AddOptions) -> String {
        format!("{:#}", plan(original, options).err().unwrap())
    }

    #[test]
    fn new_provider_in_an_empty_file() {
        let plan = plan("", &add("my-api")).unwrap();
        assert_eq!(
            plan.text,
            "[providers.my-api]\nbase_url = \"https://gw.example.com/v1\"\nmodel = \"m1\"\napi_key_env = \"MAKO_MY_API_API_KEY\"\n"
        );
        assert!(plan.endpoint_changed && plan.changed);
    }

    #[test]
    fn init_template_comments_stay_on_top() {
        let template = crate::CONFIG_TEMPLATE;
        for default in [false, true] {
            let options = AddOptions {
                default,
                ..add("gw")
            };
            let text = plan(template, &options).unwrap().text;
            assert!(text.starts_with(template.trim_end()), "{text}");
            let added = &text[template.trim_end().len()..];
            assert!(added.starts_with("\n\n"), "{added}");
            assert_eq!(added.contains("default_provider = \"gw\"\n\n["), default);
            assert!(added.contains("[providers.gw]\n"), "{added}");
        }
    }

    #[test]
    fn hand_written_content_survives_add_and_update() {
        let original = "# 我的配置\nmax_steps = 50 # 少一点\n\n[providers.gw] # 公司\nmodel = \"old\"   # 便宜\nbase_url = 'https://a.example.com/v1'\napi_key_env = \"GW_KEY\"\nheaders = { \"X-Title\" = \"t\" }\n\n# 工具\n[mcp_servers.x]\ncommand = \"x\"\n# 结尾\n";
        let added = plan(original, &add("two")).unwrap().text;
        let start = added.find("\n[providers.two]").unwrap();
        let end = added[start..].find("\n# 工具").unwrap() + start;
        assert_eq!(format!("{}{}", &added[..start], &added[end..]), original);

        let options = AddOptions {
            name: "gw".into(),
            model: Some("new".into()),
            update: true,
            ..Default::default()
        };
        let updated = plan(original, &options).unwrap();
        assert_eq!(updated.text, original.replace("\"old\"", "\"new\""));
        assert!(!updated.endpoint_changed);
        assert_eq!(updated.provider.api_key_env, "GW_KEY");
    }

    #[test]
    fn other_toml_layouts_line_endings_and_bom() {
        for original in [
            "providers = { a = { base_url = \"https://a.example.com\", model = \"m\", api_key_env = \"A\" } }\n",
            "providers.a.base_url = \"https://a.example.com\"\nproviders.a.model = \"m\"\nproviders.a.api_key_env = \"A\"\n",
            "[providers]\na = { base_url = \"https://a.example.com\", model = \"m\", api_key_env = \"A\" }\n",
            "\u{feff}max_steps = 5\n",
            "max_steps = 5",
        ] {
            let plan = plan(original, &add("gw")).unwrap();
            assert_eq!(plan.provider.model, "m1", "{}", plan.text);
        }
        let text = plan("# 说明\r\nmax_steps = 5\r\n", &add("gw"))
            .unwrap()
            .text;
        assert_eq!(text.matches('\n').count(), text.matches("\r\n").count());
    }

    #[test]
    fn existing_names_need_update_and_builtins_keep_their_fields() {
        assert!(fails("", &add("qwen")).contains("--update"));
        let options = AddOptions {
            update: true,
            ..add("qwen")
        };
        let plan = plan("", &options).unwrap();
        assert!(!plan.text.contains("api_key_env"));
        assert_eq!(plan.provider.api_key_env, "DASHSCOPE_API_KEY");
        assert!(plan.endpoint_changed);
        assert!(
            fails(
                "",
                &AddOptions {
                    update: true,
                    ..add("typo")
                }
            )
            .contains("不存在")
        );
    }

    #[test]
    fn invalid_input_is_explained_without_echoing_a_key() {
        let missing = AddOptions {
            name: "x".into(),
            ..Default::default()
        };
        assert!(fails("", &missing).contains("--base-url 和 --model"));
        let url = |url: &str| AddOptions {
            base_url: Some(url.into()),
            ..add("x")
        };
        assert!(
            fails("", &url("https://x.example.com/v1/chat/completions"))
                .contains("请改成 https://x.example.com/v1")
        );
        assert!(fails("", &url("http://x.example.com/v1")).contains("HTTPS"));
        assert!(fails("", &add("a b")).contains("名称"));
        let key = AddOptions {
            api_key_env: Some("sk-secret-123".into()),
            ..add("x")
        };
        assert!(!fails("", &key).contains("secret"));
        assert!(fails("max_steps = 0", &add("x")).contains("现有配置"));
    }

    #[test]
    fn keys_from_a_powershell_pipe_are_cleaned() {
        assert_eq!(clean_key("\u{feff}sk-1\r\n").unwrap(), "sk-1");
        for bad in ["", " \r\n", "a b", "密钥", &"x".repeat(4097)] {
            assert!(clean_key(bad).is_err());
        }
        assert!(
            !clean_key("sk secret")
                .unwrap_err()
                .to_string()
                .contains("secret")
        );
    }
}
