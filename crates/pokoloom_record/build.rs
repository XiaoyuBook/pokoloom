use std::{fs, path::Path, process::Command};

fn git_output(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn watch_git_path(rel: &str) {
    if let Some(path) = git_output(&["rev-parse", "--git-path", rel])
        && Path::new(&path).exists()
    {
        println!("cargo:rerun-if-changed={path}");
    }
}

fn watch_tree(root: &Path) {
    if !root.exists() {
        return;
    }
    println!("cargo:rerun-if-changed={}", root.display());
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let name = entry.file_name();
            if name == "target" || name == ".git" {
                continue;
            }
            watch_tree(&path);
        } else if path.is_file() {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    watch_git_path("HEAD");
    watch_git_path("index");
    watch_git_path("packed-refs");
    if let Some(symref) = git_output(&["symbolic-ref", "-q", "HEAD"]) {
        watch_git_path(&symref);
    }

    if let Some(manifest_dir) = std::env::var_os("CARGO_MANIFEST_DIR") {
        let manifest_path = Path::new(&manifest_dir);
        if let Some(workspace_root) = manifest_path.parent().and_then(Path::parent) {
            for root_file in ["Cargo.toml", "Cargo.lock"] {
                let p = workspace_root.join(root_file);
                if p.exists() {
                    println!("cargo:rerun-if-changed={}", p.display());
                }
            }
            watch_tree(&workspace_root.join("crates"));
        } else {
            watch_tree(&manifest_path.join("src"));
        }
    }

    let mut commit =
        git_output(&["rev-parse", "--short=12", "HEAD"]).unwrap_or_else(|| "unknown".into());
    if commit != "unknown" {
        let dirty = Command::new("git")
            .args([
                "--no-optional-locks",
                "status",
                "--porcelain",
                "--untracked-files=no",
            ])
            .output()
            .ok()
            .is_some_and(|output| !output.stdout.is_empty());
        if dirty {
            commit.push_str("-dirty");
        }
    }
    println!("cargo:rustc-env=POKO_GIT_COMMIT={commit}");
}
