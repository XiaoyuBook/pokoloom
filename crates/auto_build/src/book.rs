//! 大图纸的施工进度文件。只读写文件，不碰设备。
//!
//! 只记画面已确认放下的方块。每做完一步整份重写：先写到旁边的临时文件并落盘，再换名顶替，
//! 因此断电时留下的要么是上一步的、要么是这一步的，不会是半份。读入时核对校验值、图纸与当前这趟的
//! 推演，任何一处对不上都拒绝，绝不当成从头开始。

use crate::{
    air::{Fly, Sky, cover, spot},
    batch::Leg,
    plan::{Cell, Column},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

const FORMAT: &str = "pokoloom-progress";
const VERSION: &str = "0.1";

/// 正在做的一趟。
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Trip {
    /// 出发格，以建筑近侧左角为原点。
    pub start: Column,
    pub steps: Vec<Fly>,
    /// 下一步是第几步，前面的都已确认。
    pub next: usize,
    /// 已经开工。此后中断，`next` 这一步可能做了却没来得及确认。
    pub begun: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Body {
    format: String,
    format_version: String,
    /// 图纸指纹。
    blueprint: String,
    /// 建筑放在场地哪一格；没用场地文件时没有。
    site: Option<Column>,
    /// 做完了几趟，含中途断掉的。
    trips: u32,
    /// 已确认的方块：图纸全部方块按层、远近、左右排好后的若干 `[起始序号, 个数]`。
    done: Vec<(usize, usize)>,
    trip: Option<Trip>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct File {
    check: String,
    body: Body,
}

/// 打开着的进度文件。
#[derive(Debug)]
pub struct Book {
    path: PathBuf,
    cells: Vec<Cell>,
    done: BTreeSet<Cell>,
    body: Body,
}

/// 64 位 FNV-1a。只防损坏和拿错图纸，不防有意伪造。
fn digest(parts: impl IntoIterator<Item = u8>) -> String {
    let hash = parts.into_iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}

/// 图纸指纹：材料与全部方块的位置。改排版、改填充的分法不影响，动一块就变。
pub fn fingerprint(material: &str, cells: &BTreeSet<Cell>) -> String {
    let places = cells
        .iter()
        .flat_map(|c| [c.x, c.y, c.z])
        .flat_map(i32::to_le_bytes);
    let len = (material.len() as u64).to_le_bytes();
    digest(len.into_iter().chain(material.bytes()).chain(places))
}

fn sum(body: &Body) -> Result<String, String> {
    let bytes = serde_json::to_vec(body).map_err(|e| e.to_string())?;
    Ok(digest(bytes))
}

impl Book {
    /// 新建一份空进度。文件已存在时拒绝，免得抹掉旧进度。
    pub fn create(
        path: &Path,
        material: &str,
        cells: &BTreeSet<Cell>,
        site: Option<Column>,
    ) -> Result<Self, String> {
        // 查不清楚在不在时也不写。
        match path.try_exists() {
            Ok(false) => {}
            Ok(true) => return Err("进度文件已存在；续做时去掉 --new".into()),
            Err(e) => return Err(format!("进度文件不可读：{e}")),
        }
        let book = Self {
            path: path.into(),
            cells: cells.iter().copied().collect(),
            done: BTreeSet::new(),
            body: Body {
                format: FORMAT.into(),
                format_version: VERSION.into(),
                blueprint: fingerprint(material, cells),
                site,
                trips: 0,
                done: Vec::new(),
                trip: None,
            },
        };
        book.save()?;
        Ok(book)
    }

    /// 读入进度，图纸或建筑位置与记录不符、文件损坏或自相矛盾时拒绝。
    pub fn open(
        path: &Path,
        material: &str,
        cells: &BTreeSet<Cell>,
        site: Option<Column>,
    ) -> Result<Self, String> {
        let text = fs::read(path).map_err(|e| format!("进度文件不可读：{e}"))?;
        let bad = |why: &str| format!("进度文件不能用：{why}。请核对现场，不要当成从头开始");
        let File { check, body } =
            serde_json::from_slice(&text).map_err(|e| bad(&format!("内容损坏（{e}）")))?;
        if (body.format.as_str(), body.format_version.as_str()) != (FORMAT, VERSION) {
            return Err(bad("格式或版本不认识"));
        }
        if sum(&body)? != check {
            return Err(bad("校验值不符，内容损坏或被改过"));
        }
        if body.blueprint != fingerprint(material, cells) {
            return Err(bad("图纸变了"));
        }
        if body.site != site {
            return Err(bad(&format!(
                "建筑位置 --at 与记录不符，记录为 {:?}",
                body.site
            )));
        }
        let cells: Vec<Cell> = cells.iter().copied().collect();
        let mut done = BTreeSet::new();
        let mut from = 0;
        for &(at, len) in &body.done {
            let part = at
                .checked_add(len)
                .filter(|_| at >= from && len > 0)
                .and_then(|end| cells.get(at..end))
                .ok_or_else(|| bad("已放方块的记录越界或重叠"))?;
            done.extend(part);
            from = at + len;
        }
        let book = Self {
            path: path.into(),
            cells,
            done,
            body,
        };
        if let Some(trip) = &book.body.trip {
            book.replay(trip).map_err(|e| bad(&e))?;
        }
        Ok(book)
    }

    /// 从这趟开工前的样子推演到底，核对已确认的部分与记录一致。
    fn replay(&self, trip: &Trip) -> Result<(), String> {
        let mut sky = self.ahead(trip, &BTreeSet::new())?;
        if sky.blocks != self.done {
            return Err("当前这趟与已放方块对不上".into());
        }
        for &step in &trip.steps[trip.next..] {
            sky.apply(step)
                .map_err(|e| format!("当前这趟推演不通：{e}"))?;
        }
        if sky
            .blocks
            .iter()
            .any(|c| self.cells.binary_search(c).is_err())
        {
            return Err("当前这趟会放到图纸外面".into());
        }
        Ok(())
    }

    /// 走完已确认各步时的样子。
    fn ahead(&self, trip: &Trip, fixed: &BTreeSet<Cell>) -> Result<Sky, String> {
        let past = trip.steps.get(..trip.next).ok_or("下一步超出这一趟")?;
        let at = spot(trip.start.0, 0, trip.start.1);
        // 先走一遍空场，得出这趟放了哪些，倒推开工前的样子。
        let mut before = self.done.clone();
        for c in stamped(at, past) {
            if !before.remove(&c) {
                return Err("当前这趟与已放方块对不上".into());
            }
        }
        let mut sky = Sky::new(before, fixed.clone(), at);
        for &step in past {
            sky.apply(step)
                .map_err(|e| format!("当前这趟推演不通：{e}"))?;
        }
        Ok(sky)
    }

    fn save(&self) -> Result<(), String> {
        let io = |e: std::io::Error| format!("进度没有写下来：{e}");
        let file = File {
            check: sum(&self.body)?,
            body: self.body.clone(),
        };
        let bytes = serde_json::to_vec(&file).map_err(|e| e.to_string())?;
        let mut name = self.path.as_os_str().to_owned();
        name.push(".tmp");
        let spare = PathBuf::from(name);
        let mut out = fs::File::create(&spare).map_err(io)?;
        out.write_all(&bytes).map_err(io)?;
        out.sync_all().map_err(io)?;
        drop(out);
        fs::rename(&spare, &self.path).map_err(io)?;
        // Windows 不能打开目录来落盘，换名由文件系统日志保证。
        #[cfg(unix)]
        {
            let dir = self.path.parent().filter(|p| !p.as_os_str().is_empty());
            fs::File::open(dir.unwrap_or(Path::new(".")))
                .and_then(|d| d.sync_all())
                .map_err(io)?;
        }
        Ok(())
    }

    /// 已确认放下的方块，可直接当作 `--have`。
    pub fn have(&self) -> &BTreeSet<Cell> {
        &self.done
    }

    pub fn complete(&self) -> bool {
        self.done.len() == self.cells.len()
    }

    /// 开过工的趟数。
    pub fn trips(&self) -> u32 {
        self.body.trips
    }

    pub fn trip(&self) -> Option<&Trip> {
        self.body.trip.as_ref()
    }

    /// 可能已经放下、却没来得及确认的方块。空的就没有疑问。
    pub fn doubt(&self) -> Vec<Cell> {
        let Some(trip) = self.trip().filter(|t| t.begun) else {
            return Vec::new();
        };
        match trip.steps.get(trip.next) {
            Some(Fly::Stamp(..)) => {
                let at = spot(trip.start.0, 0, trip.start.1);
                let skip = stamped(at, &trip.steps[..trip.next]).len();
                stamped(at, &trip.steps[..=trip.next]).split_off(skip)
            }
            _ => Vec::new(),
        }
    }

    /// 人看过现场后，说明存疑的那几块在不在。
    pub fn settle(&mut self, placed: bool) -> Result<(), String> {
        if self.doubt().is_empty() {
            return Err("没有存疑的方块".into());
        }
        if placed {
            let next = self.trip().expect("存疑时一定有当前这趟").next;
            self.confirm(next)?;
        }
        // 位置已经说不准，这趟作废，从已确认的方块重新安排。
        self.body.trip = None;
        self.save()
    }

    /// 换成新的一趟。上一趟有存疑的方块时拒绝。
    pub fn assign(&mut self, leg: &Leg) -> Result<(), String> {
        if !self.doubt().is_empty() {
            return Err("上一趟还有存疑的方块，须先核对现场".into());
        }
        let trip = Trip {
            start: leg.start,
            steps: leg.steps.clone(),
            next: 0,
            begun: false,
        };
        self.replay(&trip)?;
        self.body.trip = Some(trip);
        self.save()
    }

    /// 起飞前调用：记下已经开工，并给出推演状态与从第几步做起。
    ///
    /// `from` 为 0 时须是还没开工的一趟；中途接着做时须是记下的下一步，那一步存疑而方块其实已在时，
    /// 则是它的后一步。
    pub fn begin(
        &mut self,
        from: usize,
        fixed: &BTreeSet<Cell>,
    ) -> Result<(Sky, Vec<Fly>), String> {
        let next = self.trip().ok_or("还没有安排这一趟，先用 batch-next")?.next;
        // 从存疑那步的后一步做起，等于说人看过现场，那几块已经在了。
        if from == next + 1 && !self.doubt().is_empty() {
            self.confirm(next)?;
        }
        let trip = self.trip().ok_or("还没有安排这一趟")?.clone();
        if trip.begun && (from == 0 || from != trip.next) {
            return Err(format!(
                "这一趟开过工，下一步是第 {} 步。核对现场后用 batch-next 重新安排；角色还停在原处时也可用 --from-step 续做",
                trip.next
            ));
        }
        if !trip.begun && from != 0 {
            return Err("这一趟还没开工，不能从中间做起".into());
        }
        if from == trip.steps.len() {
            return Err("这一趟已经做完，用 batch-next 安排下一趟".into());
        }
        let sky = self.ahead(&trip, fixed)?;
        // 障碍可能与安排时不同，起飞前再推演一遍。
        let mut then = sky.clone();
        for &step in &trip.steps[from..] {
            then.apply(step)
                .map_err(|e| format!("按现在的障碍走不通：{e}。用 batch-next 重新安排"))?;
        }
        if !trip.begun {
            self.body.trips += 1;
            if let Some(trip) = &mut self.body.trip {
                trip.begun = true;
            }
            self.save()?;
        }
        Ok((sky, trip.steps))
    }

    /// 第 `index` 步已由画面确认。写不下来就报错，施工须停。
    pub fn confirm(&mut self, index: usize) -> Result<(), String> {
        let placed = self.doubt();
        let trip = self.body.trip.as_mut().ok_or("没有当前这趟")?;
        if !trip.begun || trip.next != index || index >= trip.steps.len() {
            return Err(format!("进度记到第 {} 步，却收到第 {index} 步", trip.next));
        }
        trip.next += 1;
        if !placed.is_empty() {
            self.done.extend(placed);
            self.body.done = ranges(&self.cells, &self.done);
        }
        self.save()
    }
}

/// 从 `at` 照 `steps` 走，依次放下哪些格。只算位置，不管能不能放。
fn stamped(mut at: Cell, steps: &[Fly]) -> Vec<Cell> {
    let mut out = Vec::new();
    for &step in steps {
        match step {
            Fly::Lift(n) => at.y = at.y.saturating_add(n),
            Fly::Dash(dir, n) => {
                let (dx, dz) = dir.delta();
                at.x = at.x.saturating_add(dx.saturating_mul(n));
                at.z = at.z.saturating_add(dz.saturating_mul(n));
            }
            Fly::Stamp(size, tilt, y) => out.extend(cover(spot(at.x, y, at.z), size, tilt)),
            Fly::Eat(_) => {}
        }
    }
    out
}

/// 把已放的方块写成在 `cells` 里的若干段。
fn ranges(cells: &[Cell], done: &BTreeSet<Cell>) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut left = done.iter().peekable();
    for (i, c) in cells.iter().enumerate() {
        if left.next_if_eq(&c).is_none() {
            continue;
        }
        match out.last_mut() {
            Some((at, len)) if *at + *len == i => *len += 1,
            _ => out.push((i, 1)),
        }
    }
    out
}
