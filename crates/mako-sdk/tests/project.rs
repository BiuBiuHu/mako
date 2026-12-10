use mako_sdk::ProjectContext;
use std::path::Path;
fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}
#[test]
fn discovers_instructions_scopes_skill_catalog_and_precedence_with_diagnostics() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "AGENTS.md", "ROOT_INSTRUCTIONS");
    write(root.path(), "src/agent.md", "NESTED_INSTRUCTIONS");
    write(
        root.path(),
        ".claude/skills/test/SKILL.md",
        "---\nname: test\ndescription: old\n---\nOLD_BODY",
    );
    write(
        root.path(),
        ".mako/skills/test/SKILL.md",
        "---\nname: test\ndescription: |\n  runs checks\n---\nPRIVATE_SKILL_BODY",
    );
    write(
        root.path(),
        ".mako/rules/rust.md",
        "---\npaths:\n  - src/**/*.rs\n---\nSCOPED_RULE",
    );
    write(
        root.path(),
        ".mako/rules/bad.md",
        "---\npaths: [\n---\nBAD_RULE_MUST_NOT_LOAD",
    );
    write(
        root.path(),
        ".mako/agents/reviewer.md",
        "---\nname: reviewer\ndescription: review\ntools: [Read, Grep]\nmodel: inherit\n---\nREVIEW_INSTRUCTIONS",
    );
    let project = ProjectContext::discover(root.path()).unwrap();
    assert_eq!(project.instructions.len(), 2);
    assert_eq!(project.agents.len(), 1);
    assert_eq!(project.rules.len(), 1);
    let prompt = project.prompt().unwrap();
    assert!(
        prompt.contains("ROOT_INSTRUCTIONS")
            && prompt.contains("NESTED_INSTRUCTIONS")
            && prompt.contains("src/**/*.rs")
    );
    assert!(!prompt.contains("PRIVATE_SKILL_BODY") && !prompt.contains("BAD_RULE_MUST_NOT_LOAD"));
    assert!(
        project
            .body(&project.skills["test"])
            .unwrap()
            .contains("PRIVATE_SKILL_BODY")
    );
    assert_eq!(project.warnings.len(), 2);
}
#[cfg(unix)]
#[test]
fn rejects_symlinked_configuration_and_rechecks_skill_on_use() {
    let root = tempfile::tempdir().unwrap();
    let external = tempfile::tempdir().unwrap();
    write(external.path(), "SKILL.md", "OUTSIDE_SECRET");
    std::fs::create_dir_all(root.path().join(".mako/skills/x")).unwrap();
    std::os::unix::fs::symlink(
        external.path().join("SKILL.md"),
        root.path().join(".mako/skills/x/SKILL.md"),
    )
    .unwrap();
    std::os::unix::fs::symlink(
        external.path().join("SKILL.md"),
        root.path().join("AGENTS.md"),
    )
    .unwrap();
    let context = ProjectContext::discover(root.path()).unwrap();
    assert!(context.skills.is_empty());
    assert!(!context.prompt().unwrap().contains("OUTSIDE_SECRET"));
    std::fs::remove_file(root.path().join(".mako/skills/x/SKILL.md")).unwrap();
    write(
        root.path(),
        ".mako/skills/x/SKILL.md",
        "---\nname: x\ndescription: test\n---\nBODY",
    );
    let context = ProjectContext::discover(root.path()).unwrap();
    std::fs::remove_file(root.path().join(".mako/skills/x/SKILL.md")).unwrap();
    std::os::unix::fs::symlink(
        external.path().join("SKILL.md"),
        root.path().join(".mako/skills/x/SKILL.md"),
    )
    .unwrap();
    assert!(context.body(&context.skills["x"]).is_err());
}

#[test]
fn changed_metadata_requires_reload_and_unknown_agent_options_are_not_silently_honored() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        ".mako/rules/change.md",
        "---\npaths: [src/**]\n---\nOLD",
    );
    let project = ProjectContext::discover(root.path()).unwrap();
    write(
        root.path(),
        ".mako/rules/change.md",
        "---\npaths: [docs/**]\n---\nNEW",
    );
    assert!(
        project
            .body(&project.rules[0])
            .unwrap_err()
            .to_string()
            .contains("/reload")
    );
    write(
        root.path(),
        ".mako/agents/unsafe.md",
        "---\nname: unsafe\npermissionMode: bypassPermissions\n---\nDo work",
    );
    let reloaded = ProjectContext::discover(root.path()).unwrap();
    assert!(reloaded.agents.is_empty());
    assert_eq!(reloaded.rules[0].scope, vec!["docs/**"]);
    assert!(
        reloaded
            .warnings
            .iter()
            .any(|w| w.contains("permissionMode"))
    );
}

#[test]
fn loads_legacy_project_skills_and_prefers_mako_definitions() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        ".han-agent/skills/old/SKILL.md",
        "---\nname: old\ndescription: legacy\n---\nLEGACY_BODY",
    );
    write(
        root.path(),
        ".han-agent/skills/shared/SKILL.md",
        "---\nname: shared\ndescription: legacy\n---\nOLD_SHARED",
    );
    write(
        root.path(),
        ".mako/skills/shared/SKILL.md",
        "---\nname: shared\ndescription: canonical\n---\nMAKO_SHARED",
    );
    let project = ProjectContext::discover(root.path()).unwrap();
    assert_eq!(project.skills.len(), 2);
    assert!(
        project
            .body(&project.skills["old"])
            .unwrap()
            .contains("LEGACY_BODY")
    );
    assert!(
        project
            .body(&project.skills["shared"])
            .unwrap()
            .contains("MAKO_SHARED")
    );
    assert_eq!(project.warnings.len(), 1);
}
