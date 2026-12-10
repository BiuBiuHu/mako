//! grep / glob tools (docs/grep-glob/04-engineering/technical-design.md).
use mako_sdk::tools::{Permissions, WorkspaceTools};
use serde_json::{Value, json};
use std::path::Path;

fn workspace() -> (tempfile::TempDir, WorkspaceTools) {
    let directory = tempfile::tempdir().unwrap();
    let tools = WorkspaceTools::new(directory.path(), Permissions::default()).unwrap();
    (directory, tools)
}

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

async fn ok(tools: &WorkspaceTools, name: &str, args: Value) -> Value {
    let value = tools.execute(name, &args.to_string()).await;
    assert_eq!(value["ok"], true, "{value}");
    value["result"].clone()
}

async fn err(tools: &WorkspaceTools, name: &str, args: Value) -> String {
    let value = tools.execute(name, &args.to_string()).await;
    assert_eq!(value["ok"], false, "{value}");
    value["error"].as_str().unwrap().to_owned()
}

fn fixture() -> (tempfile::TempDir, WorkspaceTools) {
    let (dir, tools) = workspace();
    let root = dir.path();
    write(
        root,
        "src/lib.rs",
        "fn alpha_test() {}\nfn beta() {}\nfn gamma_test() {}\n",
    );
    write(
        root,
        "src/util/mod.rs",
        "// TODO: Fix\nfn delta_test() {}\n",
    );
    write(root, "docs/notes.md", "alpha_test appears in docs\n");
    write(root, "a.(b).txt", "price is $5.00 (approx)\n");
    write(root, ".gitignore", "ignored.rs\n");
    write(root, "ignored.rs", "fn ignored_test() {}\n");
    write(root, ".hidden.rs", "fn hidden_test() {}\n");
    write(root, "target/debug/out.rs", "fn built_test() {}\n");
    std::fs::write(root.join("bin.rs"), [0xff, 0xfe, b'_', b't']).unwrap();
    (dir, tools)
}

fn paths(result: &Value, key: &str) -> Vec<String> {
    let mut paths: Vec<String> = result[key]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            v.as_str()
                .map_or_else(|| v["path"].as_str().unwrap().to_owned(), str::to_owned)
        })
        .collect();
    paths.sort();
    paths.dedup();
    paths
}

#[tokio::test]
async fn grep_matches_regex_and_respects_ignore_rules() {
    let (_dir, tools) = fixture();
    let result = ok(&tools, "grep", json!({"pattern":r"fn \w+_test\("})).await;
    assert_eq!(paths(&result, "matches"), ["src/lib.rs", "src/util/mod.rs"]);
    let lines: Vec<_> = result["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["path"].as_str().unwrap(), m["line"].as_u64().unwrap()))
        .collect();
    assert!(lines.contains(&("src/lib.rs", 1)) && lines.contains(&("src/lib.rs", 3)));
    assert!(lines.contains(&("src/util/mod.rs", 2)));
    assert_eq!(result["truncated"], false);
    // Non-UTF-8 files are skipped, not fatal.
    assert!(result["skipped"].as_u64().unwrap() >= 1);
}

#[tokio::test]
async fn grep_literal_case_and_glob_filter() {
    let (_dir, tools) = fixture();
    // Metacharacters are plain text with literal=true.
    let literal = ok(
        &tools,
        "grep",
        json!({"pattern":"$5.00 (approx)","literal":true}),
    )
    .await;
    assert_eq!(paths(&literal, "matches"), ["a.(b).txt"]);
    // Without literal it is a regex and "(approx)" is a group: "$" anchors, so no match.
    let regex = ok(&tools, "grep", json!({"pattern":"$5.00 (approx)"})).await;
    assert!(regex["matches"].as_array().unwrap().is_empty());
    let insensitive = ok(
        &tools,
        "grep",
        json!({"pattern":"todo: fix","case_insensitive":true}),
    )
    .await;
    assert_eq!(paths(&insensitive, "matches"), ["src/util/mod.rs"]);
    let sensitive = ok(&tools, "grep", json!({"pattern":"todo: fix"})).await;
    assert!(sensitive["matches"].as_array().unwrap().is_empty());
    // "*.rs" without '/' matches file names anywhere; a path glob is anchored.
    let only_rs = ok(
        &tools,
        "grep",
        json!({"pattern":"alpha_test","glob":"*.rs"}),
    )
    .await;
    assert_eq!(paths(&only_rs, "matches"), ["src/lib.rs"]);
    let anchored = ok(
        &tools,
        "grep",
        json!({"pattern":"_test","glob":"src/util/*.rs"}),
    )
    .await;
    assert_eq!(paths(&anchored, "matches"), ["src/util/mod.rs"]);
    // Glob is relative to `path`.
    let scoped = ok(
        &tools,
        "grep",
        json!({"pattern":"_test","path":"src","glob":"util/*.rs"}),
    )
    .await;
    assert_eq!(paths(&scoped, "matches"), ["src/util/mod.rs"]);
    // A single file as path.
    let file = ok(
        &tools,
        "grep",
        json!({"pattern":"beta","path":"src/lib.rs"}),
    )
    .await;
    assert_eq!(file["matches"][0]["line"], 2);
}

#[tokio::test]
async fn grep_output_modes() {
    let (_dir, tools) = fixture();
    let files = ok(
        &tools,
        "grep",
        json!({"pattern":"_test","output_mode":"files_with_matches"}),
    )
    .await;
    assert_eq!(
        paths(&files, "files"),
        ["docs/notes.md", "src/lib.rs", "src/util/mod.rs"]
    );
    let counts = ok(
        &tools,
        "grep",
        json!({"pattern":"_test","output_mode":"count"}),
    )
    .await;
    assert_eq!(counts["total"], 4);
    let lib = counts["counts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["path"] == "src/lib.rs")
        .unwrap();
    assert_eq!(lib["count"], 2);
}

#[tokio::test]
async fn grep_context_lines_are_marked_and_not_repeated() {
    let (dir, tools) = workspace();
    write(dir.path(), "f.txt", "a\nHIT\nb\nHIT\nc\nd\ne\nHIT\n");
    let result = ok(&tools, "grep", json!({"pattern":"HIT","context":1})).await;
    let lines: Vec<(u64, bool)> = result["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["line"].as_u64().unwrap(), m["match"].as_bool().unwrap()))
        .collect();
    assert_eq!(
        lines,
        [
            (1, false),
            (2, true),
            (3, false),
            (4, true),
            (5, false),
            (7, false),
            (8, true)
        ]
    );
}

#[tokio::test]
async fn grep_limits_and_truncation() {
    let (dir, tools) = workspace();
    write(dir.path(), "many.txt", &"x\n".repeat(50));
    let limited = ok(&tools, "grep", json!({"pattern":"x","max_results":10})).await;
    assert_eq!(limited["matches"].as_array().unwrap().len(), 10);
    assert_eq!(limited["truncated"], true);
    let exact = ok(&tools, "grep", json!({"pattern":"x","max_results":50})).await;
    assert_eq!(exact["matches"].as_array().unwrap().len(), 50);
    assert_eq!(exact["truncated"], false);
    write(dir.path(), "long.txt", &format!("{}\n", "y".repeat(5000)));
    let long = ok(&tools, "grep", json!({"pattern":"y+"})).await;
    assert!(long["matches"][0]["text"].as_str().unwrap().len() < 400);
    for n in 0..3 {
        write(dir.path(), &format!("f{n}.txt"), "z\n");
    }
    let files = ok(
        &tools,
        "grep",
        json!({"pattern":"z","output_mode":"files_with_matches","max_results":3}),
    )
    .await;
    assert_eq!(files["truncated"], false);
    let files = ok(
        &tools,
        "grep",
        json!({"pattern":"z","output_mode":"files_with_matches","max_results":2}),
    )
    .await;
    assert_eq!(files["truncated"], true);
}

#[tokio::test]
async fn grep_rejects_bad_input() {
    let (_dir, tools) = fixture();
    assert!(
        err(&tools, "grep", json!({"pattern":"(unclosed"}))
            .await
            .contains("正则无效")
    );
    // Lookaround is unsupported by the linear-time engine.
    assert!(
        err(&tools, "grep", json!({"pattern":"a(?=b)"}))
            .await
            .contains("正则无效")
    );
    // Huge compiled programs are refused instead of exhausting memory.
    assert!(
        err(&tools, "grep", json!({"pattern":"(a{1000}){1000}"}))
            .await
            .contains("正则无效")
    );
    err(&tools, "grep", json!({"pattern":""})).await;
    err(&tools, "grep", json!({"pattern":"x","context":11})).await;
    err(&tools, "grep", json!({"pattern":"x","max_results":0})).await;
    err(&tools, "grep", json!({"pattern":"x","output_mode":"lines"})).await;
    err(&tools, "grep", json!({"pattern":"x","typo":1})).await;
    err(&tools, "grep", json!({"pattern":"x","glob":"[bad"})).await;
    err(&tools, "grep", json!({"pattern":"x","path":"../"})).await;
    err(&tools, "grep", json!({"pattern":"x","path":"/etc"})).await;
    err(&tools, "grep", json!({"pattern":"x","path":"missing"})).await;
}

#[tokio::test]
async fn glob_finds_files_newest_first() {
    let (dir, tools) = fixture();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    std::fs::File::options()
        .write(true)
        .open(dir.path().join("src/lib.rs"))
        .unwrap()
        .set_modified(old)
        .unwrap();
    let all = ok(&tools, "glob", json!({"pattern":"**/*.rs"})).await;
    // "**/" also matches zero directories; content (even non-UTF-8) is irrelevant.
    assert_eq!(
        paths(&all, "files"),
        ["bin.rs", "src/lib.rs", "src/util/mod.rs"]
    );
    let files = all["files"].as_array().unwrap();
    assert_eq!(
        files.last().unwrap(),
        "src/lib.rs",
        "oldest last: {files:?}"
    );
    // No '/' means file name anywhere; ignored, hidden and build output are excluded.
    let by_name = ok(&tools, "glob", json!({"pattern":"*.rs"})).await;
    assert_eq!(
        paths(&by_name, "files"),
        ["bin.rs", "src/lib.rs", "src/util/mod.rs"]
    );
    let anchored = ok(&tools, "glob", json!({"pattern":"src/*.rs"})).await;
    assert_eq!(paths(&anchored, "files"), ["src/lib.rs"]);
    let scoped = ok(&tools, "glob", json!({"pattern":"*.rs","path":"src/util"})).await;
    assert_eq!(paths(&scoped, "files"), ["src/util/mod.rs"]);
    let limited = ok(&tools, "glob", json!({"pattern":"*.rs","max_results":1})).await;
    assert_eq!(limited["files"].as_array().unwrap().len(), 1);
    assert_eq!(limited["total_matched"], 3);
    assert_eq!(limited["truncated"], true);
    err(&tools, "glob", json!({"pattern":"[bad"})).await;
    err(
        &tools,
        "glob",
        json!({"pattern":"*.rs","path":"src/lib.rs"}),
    )
    .await;
    err(&tools, "glob", json!({"pattern":"*.rs","path":".."})).await;
}

#[cfg(unix)]
#[tokio::test]
async fn symlinks_are_never_followed() {
    let (dir, tools) = workspace();
    let outside = tempfile::tempdir().unwrap();
    write(outside.path(), "secret.rs", "SECRET_TOKEN\n");
    std::os::unix::fs::symlink(outside.path(), dir.path().join("linked")).unwrap();
    std::os::unix::fs::symlink(outside.path().join("secret.rs"), dir.path().join("file.rs"))
        .unwrap();
    let hits = ok(&tools, "grep", json!({"pattern":"SECRET_TOKEN"})).await;
    assert!(hits["matches"].as_array().unwrap().is_empty(), "{hits}");
    let files = ok(&tools, "glob", json!({"pattern":"**/*.rs"})).await;
    assert!(files["files"].as_array().unwrap().is_empty(), "{files}");
    err(
        &tools,
        "grep",
        json!({"pattern":"SECRET_TOKEN","path":"linked"}),
    )
    .await;
    err(
        &tools,
        "grep",
        json!({"pattern":"SECRET_TOKEN","path":"file.rs"}),
    )
    .await;
    err(&tools, "glob", json!({"pattern":"*.rs","path":"linked"})).await;
}
