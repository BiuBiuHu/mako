use mako_sdk::tools::{Permissions, WorkspaceTools};
use serde_json::{Value, json};

fn workspace(write: bool, shell: bool) -> (tempfile::TempDir, WorkspaceTools) {
    let directory = tempfile::tempdir().unwrap();
    let tools = WorkspaceTools::new(directory.path(), Permissions { write, shell }).unwrap();
    (directory, tools)
}

async fn call(tools: &WorkspaceTools, name: &str, args: Value) -> Value {
    tools.execute(name, &args.to_string()).await
}

#[tokio::test]
async fn creates_edits_and_reads_unicode_without_losing_newline() {
    let (dir, tools) = workspace(true, false);
    let result = call(
        &tools,
        "write_file",
        json!({"path":"src/你好.rs","content":"fn hello() {\n    // 你好\n}\n"}),
    )
    .await;
    assert_eq!(result["ok"], true);
    assert_eq!(
        call(
            &tools,
            "edit_file",
            json!({"path":"src/你好.rs","old_text":"你好","new_text":"世界"})
        )
        .await["ok"],
        true
    );
    let read = call(
        &tools,
        "read_file",
        json!({"path":"src/你好.rs","start_line":2,"max_lines":1}),
    )
    .await;
    assert_eq!(read["result"]["text"], "2:     // 世界");
    assert!(
        std::fs::read_to_string(dir.path().join("src/你好.rs"))
            .unwrap()
            .ends_with("}\n")
    );
}

#[tokio::test]
async fn ambiguous_edits_do_not_modify_file() {
    let (dir, tools) = workspace(true, false);
    std::fs::write(dir.path().join("a"), "same same").unwrap();
    for old in ["same", "absent", ""] {
        assert_eq!(
            call(
                &tools,
                "edit_file",
                json!({"path":"a","old_text":old,"new_text":"bad"})
            )
            .await["ok"],
            false
        );
    }
    assert_eq!(
        std::fs::read_to_string(dir.path().join("a")).unwrap(),
        "same same"
    );
}

#[tokio::test]
async fn denies_mutation_even_if_model_invents_unauthorized_tool_call() {
    let (dir, tools) = workspace(false, false);
    let names: Vec<_> = tools
        .definitions()
        .iter()
        .map(|d| d["function"]["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names, ["list_files", "read_file", "grep", "glob"]);
    assert_eq!(
        call(&tools, "write_file", json!({"path":"a","content":"bad"})).await["ok"],
        false
    );
    assert_eq!(
        call(&tools, "run_command", json!({"command":"touch forbidden"})).await["ok"],
        false
    );
    assert!(!dir.path().join("a").exists());
    assert!(!dir.path().join("forbidden").exists());
}

#[tokio::test]
async fn rejects_path_escape_and_git_writes() {
    let (_dir, tools) = workspace(true, false);
    for path in [
        "../outside",
        "a/../../outside",
        "/tmp/han-forbidden",
        ".git/config",
        "a/.git/config",
    ] {
        assert_eq!(
            call(&tools, "write_file", json!({"path":path,"content":"bad"})).await["ok"],
            false,
            "{path}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn rejects_symlink_and_hardlink_writes() {
    let (dir, tools) = workspace(true, false);
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret"), "unchanged").unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("link")).unwrap();
    assert_eq!(
        call(&tools, "read_file", json!({"path":"link/secret"})).await["ok"],
        false
    );
    assert_eq!(
        call(
            &tools,
            "write_file",
            json!({"path":"link/secret","content":"bad"})
        )
        .await["ok"],
        false
    );
    std::fs::hard_link(outside.path().join("secret"), dir.path().join("hard")).unwrap();
    assert_eq!(
        call(&tools, "write_file", json!({"path":"hard","content":"bad"})).await["ok"],
        false
    );
    assert_eq!(
        std::fs::read_to_string(outside.path().join("secret")).unwrap(),
        "unchanged"
    );
}

#[tokio::test]
async fn list_and_search_honor_gitignore_and_skip_hidden_and_build_output() {
    let (dir, tools) = workspace(false, false);
    std::fs::write(dir.path().join(".gitignore"), "ignored.txt\n").unwrap();
    for name in ["visible.txt", "ignored.txt", ".env"] {
        std::fs::write(dir.path().join(name), "needle").unwrap();
    }
    std::fs::create_dir(dir.path().join("target")).unwrap();
    std::fs::write(dir.path().join("target/build"), "needle").unwrap();
    let list = call(&tools, "list_files", json!({"path":"."})).await;
    assert_eq!(list["result"]["files"], json!(["visible.txt"]));
    let search = call(&tools, "search", json!({"path":".","query":"needle"})).await;
    assert_eq!(search["result"]["matches"].as_array().unwrap().len(), 1);
    assert_eq!(search["result"]["matches"][0]["path"], "visible.txt");
}

#[tokio::test]
async fn invalid_arguments_and_nontext_files_return_tool_errors() {
    let (dir, tools) = workspace(true, false);
    std::fs::write(dir.path().join("binary"), [0xff, 0xfe]).unwrap();
    for (tool, args) in [
        ("read_file", json!({"path":"binary"})),
        ("read_file", json!({"path":"."})),
        ("list_files", json!({"path":".","max_depth":0})),
        ("search", json!({"path":".","query":""})),
        ("write_file", json!({"path":"a","content":"x","typo":true})),
        ("unknown", json!({})),
    ] {
        assert_eq!(call(&tools, tool, args).await["ok"], false);
    }
    assert_eq!(tools.execute("read_file", "{bad").await["ok"], false);
}

#[cfg(unix)]
#[tokio::test]
async fn shell_returns_exit_status_and_bounds_output() {
    let (_dir, tools) = workspace(false, true);
    let result = call(
        &tools,
        "run_command",
        json!({"command":"printf hello; printf problem >&2; exit 7"}),
    )
    .await;
    assert_eq!(result["result"]["stdout"], "hello");
    assert_eq!(result["result"]["stderr"], "problem");
    assert_eq!(result["result"]["exit_code"], 7);
    let result = call(
        &tools,
        "run_command",
        json!({"command":"yes x | head -c 100000"}),
    )
    .await;
    assert!(result["result"]["stdout"].as_str().unwrap().len() < 33_000);
    assert!(
        result["result"]["stdout"]
            .as_str()
            .unwrap()
            .contains("截断")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn timeout_terminates_descendants_before_delayed_side_effect() {
    let (dir, tools) = workspace(false, true);
    let result = call(
        &tools,
        "run_command",
        json!({"command":"(sleep 2; touch escaped) & wait","timeout_secs":1}),
    )
    .await;
    assert_eq!(result["result"]["timed_out"], true);
    tokio::time::sleep(std::time::Duration::from_millis(1300)).await;
    assert!(!dir.path().join("escaped").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn cancelling_command_future_terminates_process_group() {
    let (dir, tools) = workspace(false, true);
    let future = call(
        &tools,
        "run_command",
        json!({"command":"(sleep 1; touch cancelled) & wait"}),
    );
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(100), future)
            .await
            .is_err()
    );
    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    assert!(!dir.path().join("cancelled").exists());
}

#[cfg(windows)]
#[tokio::test]
async fn windows_shell_uses_cmd_and_captures_status() {
    let (dir, tools) = workspace(false, true);
    let result = call(
        &tools,
        "run_command",
        json!({"command":"echo hello> output.txt & echo problem 1>&2 & exit /b 7"}),
    )
    .await;
    assert_eq!(result["ok"], true);
    assert_eq!(result["result"]["exit_code"], 7);
    assert!(
        result["result"]["stderr"]
            .as_str()
            .unwrap()
            .contains("problem")
    );
    assert!(
        std::fs::read_to_string(dir.path().join("output.txt"))
            .unwrap()
            .contains("hello")
    );
}

#[cfg(windows)]
#[tokio::test]
async fn windows_cancel_and_timeout_kill_delayed_descendants() {
    let (dir, tools) = workspace(false, true);
    let script = "powershell.exe -NoProfile -NonInteractive -Command \"Start-Sleep -Seconds 2; Set-Content escaped.txt bad\"";
    let result = call(
        &tools,
        "run_command",
        json!({"command":script,"timeout_secs":1}),
    )
    .await;
    assert_eq!(result["result"]["timed_out"], true);
    tokio::time::sleep(std::time::Duration::from_millis(2200)).await;
    assert!(!dir.path().join("escaped.txt").exists());
    let future = call(&tools, "run_command", json!({"command":script}));
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(500), future)
            .await
            .is_err()
    );
    tokio::time::sleep(std::time::Duration::from_millis(2200)).await;
    assert!(!dir.path().join("escaped.txt").exists());
}
