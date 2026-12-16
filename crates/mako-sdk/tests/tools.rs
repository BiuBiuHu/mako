use mako_sdk::tools::{Permissions, WorkspaceTools};
use serde_json::{Value, json};

fn workspace(write: bool, shell: bool) -> (tempfile::TempDir, WorkspaceTools) {
    let directory = tempfile::tempdir().unwrap();
    let tools = WorkspaceTools::new(
        directory.path(),
        Permissions {
            write,
            shell,
            mcp: false,
            web: false,
        },
    )
    .unwrap();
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
        ".GIT/config",
        ".Git/hooks/pre-commit",
        "sub/.gIt/config",
        ".git./config",
        ".git /config",
        ".git::$INDEX_ALLOCATION/config",
        "GIT~1/config",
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

#[cfg(unix)]
#[tokio::test]
async fn new_files_follow_umask_and_existing_modes_are_kept() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, tools) = workspace(true, false);
    let created = call(
        &tools,
        "write_file",
        json!({"path":"new.txt","content":"x"}),
    )
    .await;
    assert_eq!(created["ok"], true, "{created}");
    let mode = std::fs::metadata(dir.path().join("new.txt"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    // Ordinary file creation: 0o666 filtered by umask (0o644 with the usual 022), never 0o600.
    let umask = unsafe {
        let old = libc::umask(0);
        libc::umask(old);
        old
    } as u32;
    assert_eq!(mode, 0o666 & !umask);

    let script = dir.path().join("run.sh");
    std::fs::write(&script, "echo old\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let edited = call(
        &tools,
        "edit_file",
        json!({"path":"run.sh","old_text":"old","new_text":"new"}),
    )
    .await;
    assert_eq!(edited["ok"], true, "{edited}");
    let mode = std::fs::metadata(&script).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o755);
}

#[cfg(unix)]
#[tokio::test]
async fn finished_command_with_background_child_is_not_reported_as_timeout() {
    let (_dir, tools) = workspace(false, true);
    let started = std::time::Instant::now();
    let result = call(
        &tools,
        "run_command",
        json!({"command":"echo started; sleep 30 &","timeout_secs":20}),
    )
    .await;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["result"]["timed_out"], false, "{result}");
    assert_eq!(result["result"]["exit_code"], 0);
    assert_eq!(result["result"]["stdout"], "started\n");
    assert!(result["result"]["note"].is_string(), "{result}");
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
}

#[cfg(unix)]
#[tokio::test]
async fn timeout_keeps_partial_output() {
    let (_dir, tools) = workspace(false, true);
    let result = call(
        &tools,
        "run_command",
        json!({"command":"echo partial; sleep 5","timeout_secs":1}),
    )
    .await;
    assert_eq!(result["result"]["timed_out"], true, "{result}");
    assert_eq!(result["result"]["stdout"], "partial\n");
}

#[cfg(unix)]
#[tokio::test]
async fn search_and_list_skip_unreadable_entries() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, tools) = workspace(false, false);
    std::fs::write(dir.path().join("a.txt"), "needle\n").unwrap();
    let locked = dir.path().join("locked");
    std::fs::create_dir(&locked).unwrap();
    std::fs::write(locked.join("b.txt"), "needle\n").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    // Root ignores permission bits, so only assert the skip when access is really denied.
    let denied = std::fs::read_dir(&locked).is_err();
    let search = call(&tools, "search", json!({"path":".","query":"needle"})).await;
    let list = call(&tools, "list_files", json!({"path":"."})).await;
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(search["ok"], true, "{search}");
    let paths: Vec<_> = search["result"]["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["path"].as_str().unwrap().to_owned())
        .collect();
    assert!(paths.contains(&"a.txt".to_owned()), "{search}");
    assert_eq!(list["ok"], true, "{list}");
    if denied {
        assert_eq!(search["result"]["skipped"], 1);
        assert_eq!(list["result"]["skipped"], 1);
    }
}

// Terminal-Bench（docs/articles/06）：`nohup cmd > log 2>&1 &` 是 agent 跑长任务的标准做法，
// 命令返回后后台任务必须继续运行；以前进程组在 drop 时被整体 SIGKILL。
#[cfg(unix)]
#[tokio::test]
async fn background_job_with_redirected_output_keeps_running() {
    let (dir, tools) = workspace(false, true);
    let result = call(
        &tools,
        "run_command",
        json!({"command":"nohup sh -c 'sleep 1; touch survived' > job.log 2>&1 & echo started"}),
    )
    .await;
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["result"]["stdout"], "started\n");
    assert!(result["result"]["note"].is_null(), "{result}");
    tokio::time::sleep(std::time::Duration::from_millis(1800)).await;
    assert!(dir.path().join("survived").exists(), "后台任务被杀掉了");
}

#[cfg(unix)]
#[tokio::test]
async fn detached_daemon_started_right_before_exit_keeps_running() {
    let (dir, tools) = workspace(false, true);
    // macOS has setsid(2), but does not ship the Linux setsid executable.
    let launcher = if cfg!(target_os = "macos") {
        "/usr/bin/perl -MPOSIX -e 'setsid() >= 0 or die $!; exec @ARGV' sh -c 'sleep 1; touch daemon'"
    } else {
        "setsid sh -c 'sleep 1; touch daemon'"
    };
    let result = call(
        &tools,
        "run_command",
        json!({"command":format!("({launcher} </dev/null >/dev/null 2>&1 &); echo ok")}),
    )
    .await;
    assert_eq!(result["ok"], true, "{result}");
    tokio::time::sleep(std::time::Duration::from_millis(1800)).await;
    assert!(
        dir.path().join("daemon").exists(),
        "setsid 启动的守护进程被杀掉了"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn long_timeouts_up_to_ten_minutes_are_accepted() {
    let (_dir, tools) = workspace(false, true);
    let ok = call(
        &tools,
        "run_command",
        json!({"command":"echo hi","timeout_secs":600}),
    )
    .await;
    assert_eq!(ok["ok"], true, "{ok}");
    assert_eq!(ok["result"]["stdout"], "hi\n");
    let too_long = call(
        &tools,
        "run_command",
        json!({"command":"echo hi","timeout_secs":601}),
    )
    .await;
    assert_eq!(too_long["ok"], false, "{too_long}");
    assert!(too_long.to_string().contains("nohup"), "{too_long}");
}

// Terminal-Bench（docs/articles/06）：题目和命令输出里的路径都是绝对路径（/app/...），
// 模型照抄后文件工具直接报“禁止绝对路径”，白白浪费一轮。
#[tokio::test]
async fn absolute_paths_inside_workspace_are_accepted() {
    let (dir, tools) = workspace(true, false);
    let root = dir.path().canonicalize().unwrap();
    let file = root.join("sub").join("a.txt");
    let written = call(
        &tools,
        "write_file",
        json!({"path": file.to_str().unwrap(), "content": "hi\n"}),
    )
    .await;
    assert_eq!(written["ok"], true, "{written}");
    let read = call(&tools, "read_file", json!({"path": file.to_str().unwrap()})).await;
    assert_eq!(read["ok"], true, "{read}");
    let listed = call(
        &tools,
        "list_files",
        json!({"path": root.to_str().unwrap()}),
    )
    .await;
    assert_eq!(listed["ok"], true, "{listed}");
}

#[tokio::test]
async fn absolute_paths_outside_workspace_are_still_rejected() {
    let (_dir, tools) = workspace(true, false);
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("x.txt");
    let result = call(
        &tools,
        "write_file",
        json!({"path": target.to_str().unwrap(), "content": "x"}),
    )
    .await;
    assert_eq!(result["ok"], false, "{result}");
    assert!(result.to_string().contains("run_command"), "{result}");
    assert!(!target.exists());
    let git = call(
        &tools,
        "write_file",
        json!({"path": _dir.path().canonicalize().unwrap().join(".git/config").to_str().unwrap(), "content": "x"}),
    )
    .await;
    assert_eq!(git["ok"], false, "{git}");
}
