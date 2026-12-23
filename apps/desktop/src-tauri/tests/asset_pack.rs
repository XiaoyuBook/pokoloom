//! 素材包读取只能落在选定的文件夹内。

use pokoloom_desktop::asset_pack::AssetPack;
use pokoloom_desktop::workspace::MAX_FILE_BYTES;
use std::fs;
use std::path::{Path, PathBuf};

/// `outside/secret.json` 与 `pack/` 同级，任何写法都不应读到它。
fn fixture(name: &str) -> (PathBuf, AssetPack) {
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(base.join("pack/textures")).unwrap();
    fs::create_dir_all(base.join("outside")).unwrap();
    fs::write(base.join("outside/secret.json"), "secret").unwrap();
    fs::write(base.join("pack/pack.json"), "{}").unwrap();
    fs::write(base.join("pack/textures/砖.PNG"), "png").unwrap();
    fs::write(base.join("pack/notes.txt"), "txt").unwrap();
    let pack = AssetPack::open(&base.join("pack")).unwrap();
    (base, pack)
}

#[test]
fn reads_files_inside_the_pack() {
    let (base, pack) = fixture("pack-inside");
    assert_eq!(pack.read("pack.json").unwrap(), b"{}");
    assert_eq!(pack.read("textures/砖.PNG").unwrap(), b"png");
    assert_eq!(pack.read("textures/none.png"), Err("file_not_found"));
    assert_eq!(pack.read("notes.txt"), Err("pack_path_forbidden"));
    fs::create_dir(base.join("pack/folder.png")).unwrap();
    assert_eq!(pack.read("folder.png"), Err("pack_path_forbidden"));
    assert!(AssetPack::open(&base.join("pack/pack.json")).is_err());
    assert!(AssetPack::open(&base.join("none")).is_err());
}

#[test]
fn no_spelling_escapes_the_pack() {
    let (base, pack) = fixture("pack-escape");
    let target = base.join("outside/secret.json");
    let absolute = target.to_str().unwrap();
    let mut paths = vec![
        String::new(),
        absolute.to_owned(),
        absolute.replace('\\', "/"),
        format!("//?/{absolute}"),
        "pack.json:stream.json".into(),
        "pack.json\0.png".into(),
        "C:pack.json".into(),
        "/outside/secret.json".into(),
    ];
    // 穷举最多四段的组合，每种分隔符都试。
    let parts = ["..", ".", "textures", "outside", "", "secret.json"];
    for n in 0..parts.len().pow(4) {
        let picked: Vec<_> = (0..4)
            .map(|i| parts[n / parts.len().pow(i) % parts.len()])
            .collect();
        for separator in ["/", "\\"] {
            paths.push(picked.join(separator));
            paths.push(format!("{}{separator}secret.json", picked.join(separator)));
        }
    }
    for path in paths {
        assert!(pack.read(&path).is_err(), "不应读到 {path:?}");
    }
}

#[test]
fn links_to_the_outside_are_refused() {
    let (base, pack) = fixture("pack-links");
    let link = base.join("pack/linked");
    link_folder(&base.join("outside"), &link);
    assert_eq!(
        fs::read(link.join("secret.json")).unwrap(),
        b"secret",
        "链接本身有效"
    );
    assert_eq!(pack.read("linked/secret.json"), Err("pack_path_forbidden"));
    // 指向包内的链接仍可使用，所选文件夹本身也可以是链接。
    link_folder(&base.join("pack/textures"), &base.join("pack/alias"));
    assert_eq!(pack.read("alias/砖.PNG").unwrap(), b"png");
    link_folder(&base.join("pack"), &base.join("chosen"));
    let chosen = AssetPack::open(&base.join("chosen")).unwrap();
    assert_eq!(chosen.read("pack.json").unwrap(), b"{}");
}

/// Windows 上用目录联接，创建它不需要管理员权限。
#[cfg(windows)]
fn link_folder(target: &Path, link: &Path) {
    // mklink 会把正斜杠当成开关。
    let native = |path: &Path| path.to_str().unwrap().replace('/', "\\");
    let done = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J", &native(link), &native(target)])
        .output()
        .unwrap();
    assert!(done.status.success(), "{done:?}");
}
#[cfg(unix)]
fn link_folder(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[test]
fn oversized_files_are_refused() {
    let (base, pack) = fixture("pack-size");
    let file = fs::File::create(base.join("pack/big.bin")).unwrap();
    file.set_len(MAX_FILE_BYTES).unwrap();
    assert_eq!(pack.read("big.bin").unwrap().len() as u64, MAX_FILE_BYTES);
    file.set_len(MAX_FILE_BYTES + 1).unwrap();
    assert_eq!(pack.read("big.bin"), Err("file_too_large"));
}
