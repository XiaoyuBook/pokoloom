//! 素材包读取。前端已检查过路径，这里不依赖它，重新做一遍约束。

use crate::error_codes::DesktopIssueCode;
use crate::workspace::{MAX_FILE_BYTES, read};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// 素材包里可能用到的文件类型。其他文件即使在文件夹内也不读取。
const EXTENSIONS: &[&str] = &["json", "png", "jpg", "jpeg", "webp", "gltf", "glb", "bin"];

pub(crate) fn allowed_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// 整个素材包的上限。读过的文件都留在界面的内存和显存里，单个文件不大也可能累计占满。
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub files: usize,
    pub bytes: u64,
}
pub const LIMITS: Limits = Limits {
    files: 4096,
    bytes: 512 * 1024 * 1024,
};

/// 用户选定的素材包文件夹。复制出来的各份共用同一份累计。
#[derive(Debug, Clone)]
pub struct AssetPack {
    /// 已解析符号链接的真实路径。
    root: PathBuf,
    limits: Limits,
    used: Arc<Mutex<Used>>,
}

/// 读过的文件和各自的大小。界面切页后会重读整个包，同一个文件只算一次。
#[derive(Debug, Default)]
struct Used {
    sizes: HashMap<PathBuf, u64>,
    total: u64,
}

impl Used {
    /// 这个文件最多还能有多大。
    fn room(&self, path: &Path, limits: Limits) -> Result<u64, &'static str> {
        let before = self.sizes.get(path);
        if before.is_none() && self.sizes.len() >= limits.files {
            return Err(DesktopIssueCode::PackTooManyFiles.as_str());
        }
        Ok(limits.bytes - (self.total - before.unwrap_or(&0)))
    }

    fn add(&mut self, path: PathBuf, size: u64, limits: Limits) -> Result<(), &'static str> {
        if size > self.room(&path, limits)? {
            return Err(DesktopIssueCode::PackTooLarge.as_str());
        }
        self.total += size;
        self.total -= self.sizes.insert(path, size).unwrap_or(0);
        Ok(())
    }
}

impl AssetPack {
    pub fn open(folder: &Path) -> io::Result<Self> {
        Self::with_limits(folder, LIMITS)
    }

    pub fn with_limits(folder: &Path, limits: Limits) -> io::Result<Self> {
        let root = fs::canonicalize(folder)?;
        if !root.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        Ok(Self {
            root,
            limits,
            used: Arc::default(),
        })
    }

    /// 读取包内文件，使用默认单文件上限（`MAX_FILE_BYTES`）。失败时返回错误码，不带任何本机路径。
    pub fn read(&self, path: &str) -> Result<Vec<u8>, &'static str> {
        self.read_bounded(path, MAX_FILE_BYTES)
    }

    /// 按调用方指定的单文件上限读取包内文件（绝不超过 `MAX_FILE_BYTES`）。
    /// 超出单文件上限时拒绝且不占用素材包总配额。
    pub fn read_bounded(&self, path: &str, max_bytes: u64) -> Result<Vec<u8>, &'static str> {
        let relative = Path::new(path);
        // 冒号在 Windows 上可以表示盘符或附加数据流；反斜杠在其他系统上不是分隔符。
        let plain = !path.is_empty()
            && !path.contains(['\\', ':', '\0'])
            && relative
                .components()
                .all(|c| matches!(c, Component::Normal(_)));
        let known = allowed_extension(relative);
        if !plain || !known {
            return Err(DesktopIssueCode::PackPathForbidden.as_str());
        }
        let real = fs::canonicalize(self.root.join(relative)).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => DesktopIssueCode::FileNotFound.as_str(),
            _ => DesktopIssueCode::FileReadFailed.as_str(),
        })?;
        // 符号链接和目录联接解析之后仍须在包内，并且是普通文件。
        if !real.starts_with(&self.root) || !real.is_file() {
            return Err(DesktopIssueCode::PackPathForbidden.as_str());
        }
        // A link may resolve to a file with a different extension.  Validate
        // the canonical target as well as the user supplied name so a
        // `foo.json -> secret.exe` link cannot cross the allow-list.
        let real_known = allowed_extension(&real);
        if !real_known {
            return Err(DesktopIssueCode::PackPathForbidden.as_str());
        }
        let limit = max_bytes.min(MAX_FILE_BYTES);
        let used = || self.used.lock().unwrap_or_else(PoisonError::into_inner);
        // 先按剩余额度限制读取量，读完再记账：同时读取的其他文件可能已经用掉了额度。
        let room = used().room(&real, self.limits)?;
        let bytes = read(&real, room.min(limit)).map_err(|(code, _)| match code {
            "file_too_large" if room < limit => DesktopIssueCode::PackTooLarge.as_str(),
            _ => code,
        })?;
        used().add(real, bytes.len() as u64, self.limits)?;
        Ok(bytes)
    }
}

/// 正在用的素材包，以及用户刚选、还没确认能用的那个。每个都有自己的编号，
/// 界面拿旧编号读不到新文件夹。清单由界面核对，核对通过后才换上，在此之前原来的照常可读。
#[derive(Debug, Default)]
pub struct Packs {
    last: u32,
    current: Option<(u32, AssetPack)>,
    offered: Option<(u32, AssetPack, PathBuf)>,
}

impl Packs {
    pub fn offer(&mut self, pack: AssetPack, folder: PathBuf) -> u32 {
        self.last += 1;
        self.offered = Some((self.last, pack, folder));
        self.last
    }

    /// 换上刚选的素材包，返回它的位置以便记住。编号不是最近一次选的时返回空。
    pub fn keep(&mut self, id: u32) -> Option<PathBuf> {
        let (id, pack, folder) = self.offered.take_if(|(offered, ..)| *offered == id)?;
        self.current = Some((id, pack));
        Some(folder)
    }

    /// 直接启用上次的素材包。
    pub fn restore(&mut self, pack: AssetPack) {
        self.last += 1;
        self.current = Some((self.last, pack));
    }

    pub fn close(&mut self) {
        self.current = None;
        self.offered = None;
    }

    pub fn current(&self) -> Option<u32> {
        self.current.as_ref().map(|(id, _)| *id)
    }

    pub fn get(&self, id: u32) -> Option<AssetPack> {
        let current = self.current.iter().map(|(id, pack)| (id, pack));
        let offered = self.offered.iter().map(|(id, pack, _)| (id, pack));
        current
            .chain(offered)
            .find(|(known, _)| **known == id)
            .map(|(_, pack)| pack.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::allowed_extension;
    use std::path::Path;

    #[test]
    fn canonical_target_extension_uses_the_same_allow_list_on_all_platforms() {
        assert!(allowed_extension(Path::new("asset.JSON")));
        assert!(allowed_extension(Path::new("model.glb")));
        assert!(!allowed_extension(Path::new("secret.exe")));
        assert!(!allowed_extension(Path::new("secret")));
    }
}
