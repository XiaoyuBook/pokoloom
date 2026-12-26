//! 素材包读取只能落在选定的文件夹内。

use pokoloom_desktop::asset_pack::{AssetPack, LIMITS, Limits, Packs};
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

/// 刚选的素材包确认之前，原来的照常可读；确认、作废和停用之后，旧编号都读不到。
#[test]
fn a_new_pack_replaces_the_old_one_only_after_it_is_kept() {
    let (base, pack) = fixture("pack-slots");
    let folder = base.join("pack");
    let mut packs = Packs::default();
    assert_eq!((packs.current(), packs.keep(1)), (None, None));
    packs.restore(pack.clone());
    let old = packs.current().unwrap();

    let bad = packs.offer(pack.clone(), base.join("bad"));
    assert!(packs.get(bad).is_some() && packs.get(old).is_some());
    assert_eq!(packs.current(), Some(old));
    // 没有确认又重新选了一次。
    let good = packs.offer(pack.clone(), folder.clone());
    assert!(packs.get(bad).is_none() && packs.keep(bad).is_none());
    assert_eq!(packs.current(), Some(old));

    assert_eq!(packs.keep(good), Some(folder.clone()));
    assert_eq!(packs.current(), Some(good));
    assert!(packs.get(old).is_none() && packs.keep(good).is_none());

    let late = packs.offer(pack, folder);
    packs.close();
    assert_eq!((packs.current(), packs.keep(late)), (None, None));
    assert!(packs.get(good).is_none() && packs.get(late).is_none());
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

#[cfg(unix)]
#[test]
fn links_cannot_change_the_allowed_extension() {
    let (base, pack) = fixture("pack-link-extension");
    fs::write(base.join("pack/secret.exe"), b"not an asset").unwrap();
    link_file(&base.join("pack/secret.exe"), &base.join("pack/alias.json"));
    assert_eq!(pack.read("alias.json"), Err("pack_path_forbidden"));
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
fn link_file(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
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

/// 按调用指定的上限（如图标 2 MiB）先于读盘拒绝超限文件，且不消耗素材包总配额；
/// 同时不能借更大的 `max_bytes` 突破 32 MiB 全局单文件上限。
#[test]
fn per_call_byte_limit_refuses_oversized_icons_without_charging_pack_budget() {
    let (base, _) = fixture("pack-bounded");
    let icon_limit: u64 = 2 * 1024 * 1024;
    let big_icon = fs::File::create(base.join("pack/oversized.png")).unwrap();
    big_icon.set_len(icon_limit + 1).unwrap();
    let model = fs::File::create(base.join("pack/model.bin")).unwrap();
    model.set_len(4 * 1024 * 1024).unwrap();

    // 总预算只有 5 MiB：如果 2 MiB+1 的图标先按 32 MiB 读入再由前端拒掉，后续 4 MiB 模型会超配额。
    let pack = AssetPack::with_limits(
        &base.join("pack"),
        Limits {
            files: 1,
            bytes: 5 * 1024 * 1024,
        },
    )
    .unwrap();
    assert_eq!(
        pack.read_bounded("oversized.png", icon_limit),
        Err("file_too_large")
    );
    // 拒绝后不占文件个数和字节配额，默认读取 4 MiB 模型仍成功。
    assert_eq!(
        pack.read("model.bin").unwrap().len() as u64,
        4 * 1024 * 1024
    );

    // 略大于 32 MiB 的稀疏文件配更大的 max_bytes，仍须受全局 MAX_FILE_BYTES 硬限约束返回 file_too_large。
    let sparse_over = fs::File::create(base.join("pack/sparse_over.bin")).unwrap();
    sparse_over.set_len(MAX_FILE_BYTES + 1).unwrap();
    let sparse_exact = fs::File::create(base.join("pack/sparse_exact.bin")).unwrap();
    sparse_exact.set_len(MAX_FILE_BYTES).unwrap();
    let large_budget = AssetPack::with_limits(
        &base.join("pack"),
        Limits {
            files: 4,
            bytes: MAX_FILE_BYTES * 2,
        },
    )
    .unwrap();
    assert_eq!(
        large_budget
            .read_bounded("sparse_over.bin", MAX_FILE_BYTES + 1024)
            .map(|b| b.len()),
        Err("file_too_large")
    );
    assert_eq!(
        large_budget
            .read_bounded("sparse_over.bin", u64::MAX)
            .map(|b| b.len()),
        Err("file_too_large")
    );
    assert_eq!(
        large_budget
            .read_bounded("sparse_exact.bin", MAX_FILE_BYTES + 1024)
            .unwrap()
            .len() as u64,
        MAX_FILE_BYTES
    );

    // 穷举边界（文件大小、调用上限、剩余包预算）：结果与零配额损耗属性始终成立。
    let tiny_path = base.join("pack/probe.png");
    let ok_path = base.join("pack/ok.bin");
    fs::write(&ok_path, [1u8; 4]).unwrap();
    for file_len in [0u64, 1, 4, 8] {
        fs::write(&tiny_path, vec![0u8; file_len as usize]).unwrap();
        for call_limit in [0u64, 1, 4, 8, MAX_FILE_BYTES + 1024] {
            let effective = call_limit.min(MAX_FILE_BYTES);
            for budget in [0u64, 3, 4, 8] {
                let bounded = AssetPack::with_limits(
                    &base.join("pack"),
                    Limits {
                        files: 1,
                        bytes: budget,
                    },
                )
                .unwrap();
                let res = bounded.read_bounded("probe.png", call_limit);
                if file_len <= effective.min(budget) {
                    assert_eq!(res.unwrap().len() as u64, file_len);
                } else if budget < effective {
                    assert_eq!(res, Err("pack_too_large"));
                } else {
                    assert_eq!(res, Err("file_too_large"));
                    // 失败时绝不占用文件数和字节配额。
                    if budget >= 4 {
                        assert_eq!(bounded.read("ok.bin").unwrap().len(), 4);
                    }
                }
            }
        }
    }
}

/// 穷举小额度和两轮读取：成功读到的不同文件，个数和总大小从不越过上限；
/// 重读不会重复计算，放得下的文件一定读得到。
#[test]
fn whole_pack_is_limited_and_rereads_are_free() {
    let (base, _) = fixture("pack-total");
    let sizes = [3_u64, 0, 5, 2];
    let name = |i: usize| format!("{i}.bin");
    for (i, size) in sizes.iter().enumerate() {
        let file = fs::File::create(base.join("pack").join(name(i))).unwrap();
        file.set_len(*size).unwrap();
    }
    for files in 0..=sizes.len() {
        for bytes in 0..=sizes.iter().sum::<u64>() {
            let pack = AssetPack::with_limits(&base.join("pack"), Limits { files, bytes }).unwrap();
            let mut read = [false; 4];
            for i in (0..sizes.len()).chain(0..sizes.len()) {
                let count = read.iter().filter(|r| **r).count();
                let total: u64 = (0..4).filter(|i| read[*i]).map(|i| sizes[i]).sum();
                let expected = if read[i] {
                    Ok(())
                } else if count == files {
                    Err("pack_too_many_files")
                } else if total + sizes[i] > bytes {
                    Err("pack_too_large")
                } else {
                    Ok(())
                };
                // 复制出来的一份也共用额度，桌面外壳每次读取都会复制。
                let actual = pack.clone().read(&name(i)).map(|b| {
                    assert_eq!(b.len() as u64, sizes[i]);
                });
                assert_eq!(actual, expected, "上限 {files} 个 {bytes} 字节，读 {i}");
                read[i] |= actual.is_ok();
            }
        }
    }
}

/// 同时读取时也不能一起越过上限，文件变大后按新的大小计算。
#[test]
fn concurrent_and_growing_reads_stay_within_the_limit() {
    let (base, _) = fixture("pack-parallel");
    let path = |i: usize| base.join("pack").join(format!("{i}.bin"));
    for i in 0..8 {
        fs::write(path(i), [0; 1000]).unwrap();
    }
    let limits = Limits {
        files: 8,
        bytes: 3500,
    };
    for _ in 0..50 {
        let pack = AssetPack::with_limits(&base.join("pack"), limits).unwrap();
        let start = std::sync::Barrier::new(8);
        let done = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8)
                .map(|i| {
                    let (pack, start) = (&pack, &start);
                    scope.spawn(move || {
                        start.wait();
                        pack.read(&format!("{i}.bin")).is_ok()
                    })
                })
                .collect();
            threads
                .into_iter()
                .map(|t| t.join().unwrap())
                .filter(|ok| *ok)
                .count()
        });
        assert_eq!(done, 3);
    }

    let pack = AssetPack::with_limits(&base.join("pack"), limits).unwrap();
    pack.read("0.bin").unwrap();
    fs::write(path(0), [0; 3000]).unwrap();
    assert_eq!(pack.read("0.bin").unwrap().len(), 3000);
    assert_eq!(pack.read("1.bin"), Err("pack_too_large"));
    fs::write(path(0), [0; 10]).unwrap();
    pack.read("0.bin").unwrap();
    pack.read("1.bin").unwrap();
}

#[test]
fn messages_state_the_real_limits() {
    assert_eq!((LIMITS.files, LIMITS.bytes), (4096, 512 << 20));
}
