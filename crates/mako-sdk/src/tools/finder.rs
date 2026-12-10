//! `grep` (regex content search) and `glob` (file pattern search).
//! Design and rationale: docs/grep-glob/04-engineering/technical-design.md
use super::*;

const MAX_SCANNED: usize = 20_000;
const MAX_READ_BYTES: u64 = 64 * 1024 * 1024;
const REGEX_SIZE_LIMIT: usize = 1024 * 1024;
const MAX_LINE: usize = 300;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GrepArgs {
    pattern: String,
    #[serde(default = "here")]
    path: String,
    glob: Option<String>,
    #[serde(default)]
    case_insensitive: bool,
    #[serde(default)]
    literal: bool,
    #[serde(default)]
    output_mode: OutputMode,
    #[serde(default)]
    context: usize,
    max_results: Option<usize>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum OutputMode {
    #[default]
    Content,
    FilesWithMatches,
    Count,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GlobArgs {
    pattern: String,
    #[serde(default = "here")]
    path: String,
    max_results: Option<usize>,
}

fn here() -> String {
    ".".into()
}

pub(super) fn definitions() -> [Value; 2] {
    [
        schema(
            "grep",
            "Search file contents with a regular expression (Rust regex syntax: no backreferences or lookaround), respecting .gitignore. Prefer this over shell grep/rg. Filter files with glob (e.g. \"*.rs\", \"src/**/*.ts\"). output_mode: content (matching lines, optional context lines), files_with_matches (paths only), count (matches per file). Set literal=true to search plain text.",
            json!({
                "pattern":{"type":"string","minLength":1},
                "path":{"type":"string","description":"Directory or file relative to workspace; default \".\""},
                "glob":{"type":"string"},
                "case_insensitive":{"type":"boolean"},
                "literal":{"type":"boolean"},
                "output_mode":{"type":"string","enum":["content","files_with_matches","count"]},
                "context":{"type":"integer","minimum":0,"maximum":10},
                "max_results":{"type":"integer","minimum":1,"maximum":500}
            }),
            &["pattern"],
        ),
        schema(
            "glob",
            "Find files by glob pattern such as \"**/*.rs\" or \"src/**/test_*.py\", respecting .gitignore. A pattern without '/' matches file names in any directory. Results are sorted by modification time, newest first.",
            json!({
                "pattern":{"type":"string","minLength":1},
                "path":{"type":"string","description":"Directory relative to workspace; default \".\""},
                "max_results":{"type":"integer","minimum":1,"maximum":1000}
            }),
            &["pattern"],
        ),
    ]
}

/// Compile a glob; a pattern without '/' matches the file name anywhere.
fn matcher(pattern: &str) -> Result<(globset::GlobMatcher, bool)> {
    let glob = globset::GlobBuilder::new(pattern)
        .literal_separator(true)
        .build()
        .with_context(|| format!("glob 模式无效：{pattern}"))?;
    Ok((glob.compile_matcher(), !pattern.contains('/')))
}

fn matches_glob(matcher: &(globset::GlobMatcher, bool), relative: &Path) -> bool {
    if matcher.1 {
        relative
            .file_name()
            .is_some_and(|name| matcher.0.is_match(Path::new(name)))
    } else {
        matcher.0.is_match(relative)
    }
}

impl WorkspaceTools {
    pub(super) fn grep(&self, arguments: &str) -> Result<Value> {
        let args: GrepArgs = serde_json::from_str(arguments)?;
        ensure!(!args.pattern.is_empty(), "pattern 不能为空");
        ensure!(args.context <= 10, "context 应为 0..=10");
        let limit = args.max_results.unwrap_or(100);
        ensure!((1..=500).contains(&limit), "max_results 应为 1..=500");
        let source = if args.literal {
            regex::escape(&args.pattern)
        } else {
            args.pattern.clone()
        };
        let regex = regex::RegexBuilder::new(&source)
            .case_insensitive(args.case_insensitive)
            .size_limit(REGEX_SIZE_LIMIT)
            .build()
            .map_err(|error| anyhow::anyhow!("正则无效：{error}"))?;
        let filter = args.glob.as_deref().map(matcher).transpose()?;
        let base = self.resolve(&args.path, false)?;
        ensure!(base.exists(), "搜索路径不存在");

        let mut lines_out = Vec::new();
        let mut files_out = Vec::new();
        let mut counts = Vec::new();
        let (mut total, mut searched, mut skipped, mut scanned) = (0usize, 0usize, 0usize, 0usize);
        let mut bytes = 0u64;
        let mut truncated = false;
        // Set once the limit is reached; the next match proves there is more.
        let mut full = false;
        'files: for entry in self.walk(&base, 20) {
            scanned += 1;
            if scanned > MAX_SCANNED {
                truncated = true;
                break;
            }
            let Ok(entry) = entry else {
                skipped += 1;
                continue;
            };
            if !entry.file_type().is_some_and(|t| t.is_file()) {
                continue;
            }
            let Ok(relative) = entry.path().strip_prefix(&self.root) else {
                skipped += 1;
                continue;
            };
            if let Some(filter) = &filter {
                let scoped = entry.path().strip_prefix(&base).unwrap_or(relative);
                if !matches_glob(filter, scoped) {
                    continue;
                }
            }
            let relative = relative.to_string_lossy().to_string();
            // Revalidate so a symlink supplied as the walk root is still rejected.
            let Ok(path) = self.resolve(&relative, false) else {
                skipped += 1;
                continue;
            };
            bytes += entry.metadata().map(|m| m.len()).unwrap_or(0);
            if bytes > MAX_READ_BYTES {
                truncated = true;
                break;
            }
            let Ok(text) = self.read_text(&path) else {
                skipped += 1;
                continue;
            };
            searched += 1;
            let lines: Vec<&str> = text.lines().collect();
            let hits: Vec<usize> = lines
                .iter()
                .enumerate()
                .filter(|(_, line)| regex.is_match(line))
                .map(|(i, _)| i)
                .collect();
            if hits.is_empty() {
                continue;
            }
            if full {
                truncated = true;
                break;
            }
            match args.output_mode {
                OutputMode::FilesWithMatches => {
                    files_out.push(relative);
                    full = files_out.len() >= limit;
                }
                OutputMode::Count => {
                    total += hits.len();
                    counts.push(json!({"path":relative,"count":hits.len()}));
                    full = counts.len() >= limit;
                }
                OutputMode::Content => {
                    // Emit each line once: matches plus surrounding context, in order.
                    let mut last_emitted: Option<usize> = None;
                    for &hit in &hits {
                        if total >= limit {
                            // More matches remain in this file.
                            truncated = true;
                            break 'files;
                        }
                        let start = hit.saturating_sub(args.context);
                        let end = (hit + args.context).min(lines.len() - 1);
                        let from = last_emitted.map_or(start, |l| start.max(l + 1));
                        for (i, line) in lines.iter().enumerate().take(end + 1).skip(from) {
                            let is_match = hits.binary_search(&i).is_ok();
                            lines_out.push(json!({"path":relative,"line":i + 1,"text":truncate(line, MAX_LINE),"match":is_match}));
                            last_emitted = Some(i);
                        }
                        total += 1;
                    }
                    full = total >= limit;
                }
            }
        }
        Ok(match args.output_mode {
            OutputMode::Content => {
                json!({"matches":lines_out,"files_searched":searched,"skipped":skipped,"truncated":truncated})
            }
            OutputMode::FilesWithMatches => {
                json!({"files":files_out,"files_searched":searched,"skipped":skipped,"truncated":truncated})
            }
            OutputMode::Count => {
                json!({"counts":counts,"total":total,"files_searched":searched,"skipped":skipped,"truncated":truncated})
            }
        })
    }

    pub(super) fn glob(&self, arguments: &str) -> Result<Value> {
        let args: GlobArgs = serde_json::from_str(arguments)?;
        ensure!(!args.pattern.is_empty(), "pattern 不能为空");
        let limit = args.max_results.unwrap_or(200);
        ensure!((1..=1000).contains(&limit), "max_results 应为 1..=1000");
        let filter = matcher(&args.pattern)?;
        let base = self.resolve(&args.path, false)?;
        ensure!(base.is_dir(), "path 必须是目录");
        let mut found = Vec::new();
        let (mut scanned, mut skipped) = (0usize, 0usize);
        let mut truncated = false;
        for entry in self.walk(&base, 20) {
            scanned += 1;
            if scanned > MAX_SCANNED {
                truncated = true;
                break;
            }
            let Ok(entry) = entry else {
                skipped += 1;
                continue;
            };
            if !entry.file_type().is_some_and(|t| t.is_file()) {
                continue;
            }
            let Ok(scoped) = entry.path().strip_prefix(&base) else {
                continue;
            };
            if !matches_glob(&filter, scoped) {
                continue;
            }
            let Ok(relative) = entry.path().strip_prefix(&self.root) else {
                skipped += 1;
                continue;
            };
            let modified = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .unwrap_or(std::time::UNIX_EPOCH);
            found.push((modified, relative.to_string_lossy().to_string()));
        }
        let total = found.len();
        found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        if found.len() > limit {
            found.truncate(limit);
            truncated = true;
        }
        let files: Vec<String> = found.into_iter().map(|(_, path)| path).collect();
        Ok(json!({"files":files,"total_matched":total,"skipped":skipped,"truncated":truncated}))
    }
}
