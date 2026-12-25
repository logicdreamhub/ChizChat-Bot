use std::{fs, path::{Path, PathBuf}, process::{Command, Output}};

fn bot_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("chizchat-check-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn check(dir: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_chizchat-bot"))
        .args(["--dir", dir.to_str().unwrap(), "check"])
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into()
}

#[test]
fn accepts_a_valid_bot() {
    let dir = bot_dir("valid");
    fs::write(dir.join("bot.toml"), "name = \"Test\"\n[faq]\nfile = \"faq.md\"\n[[command]]\nmatch = [\"hello\"]\nrun = [\"./script\"]\n").unwrap();
    fs::write(dir.join("faq.md"), "## Hi\nHello!\n").unwrap();
    fs::write(dir.join("script"), "").unwrap();
    let out = check(&dir);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains("Test is ready"), "{}", text(&out.stdout));
    assert!(!text(&out.stderr).contains("warning"), "{}", text(&out.stderr));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn rejects_missing_or_invalid_bot_toml() {
    let dir = bot_dir("bot-toml");
    let out = check(&dir);
    assert!(!out.status.success());
    let err = text(&out.stderr);
    assert!(err.contains("cannot read") && err.contains("bot.toml"), "{err}");

    fs::write(dir.join("bot.toml"), "name = \"\"\n").unwrap();
    let out = check(&dir);
    assert!(!out.status.success());
    let err = text(&out.stderr);
    assert!(err.contains("name must be 1 to 60 characters"), "{err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn rejects_missing_or_invalid_faq() {
    let dir = bot_dir("faq");
    fs::write(dir.join("bot.toml"), "name = \"Test\"\n[faq]\nfile = \"faq.md\"\n").unwrap();
    let out = check(&dir);
    assert!(!out.status.success());
    let err = text(&out.stderr);
    assert!(err.contains("cannot read the FAQ file"), "{err}");

    fs::write(dir.join("faq.md"), "## Hi\n").unwrap();
    let out = check(&dir);
    assert!(!out.status.success());
    let err = text(&out.stderr);
    assert!(err.contains("no answer under"), "{err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn warns_when_a_command_program_is_missing() {
    let dir = bot_dir("program");
    fs::write(dir.join("bot.toml"), "name = \"Test\"\n[[command]]\nmatch = [\"x\"]\nrun = [\"no-such-program-chizchat\"]\n").unwrap();
    let out = check(&dir);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let err = text(&out.stderr);
    assert!(err.contains("warning") && err.contains("no-such-program-chizchat"), "{err}");
    fs::remove_dir_all(dir).unwrap();
}
