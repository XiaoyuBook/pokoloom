//! 素材包读取。前端已检查过路径，这里不依赖它，重新做一遍约束。

use crate::workspace::{MAX_FILE_BYTES, read};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

/// 素材包里可能用到的文件类型。其他文件即使在文件夹内也不读取。
const EXTENSIONS: &[&str] = &["json", "png", "jpg", "jpeg", "webp", "gltf", "glb", "bin"];

/// 用户选定的素材包文件夹。
#[derive(Debug, Clone)]
pub struct AssetPack {
    /// 已解析符号链接的真实路径。
    root: PathBuf,
}

impl AssetPack {
    pub fn open(folder: &Path) -> io::Result<Self> {
        let root = fs::canonicalize(folder)?;
        if !root.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        Ok(Self { root })
    }

    /// 读取包内文件。失败时返回错误码，不带任何本机路径。
    pub fn read(&self, path: &str) -> Result<Vec<u8>, &'static str> {
        let relative = Path::new(path);
        // 冒号在 Windows 上可以表示盘符或附加数据流；反斜杠在其他系统上不是分隔符。
        let plain = !path.is_empty()
            && !path.contains(['\\', ':', '\0'])
            && relative
                .components()
                .all(|c| matches!(c, Component::Normal(_)));
        let known = relative
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()));
        if !plain || !known {
            return Err("pack_path_forbidden");
        }
        let real = fs::canonicalize(self.root.join(relative)).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => "file_not_found",
            _ => "file_read_failed",
        })?;
        // 符号链接和目录联接解析之后仍须在包内，并且是普通文件。
        if !real.starts_with(&self.root) || !real.is_file() {
            return Err("pack_path_forbidden");
        }
        read(&real, MAX_FILE_BYTES).map_err(|(code, _)| code)
    }
}
