//! 只追加的单写作业账。重放时只接受本地重新推演出的下一步。
use crate::{plan::Cell, run::STACK};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fs::File,
    io::{Read, Write},
    path::Path,
};
pub type Cells = BTreeSet<Cell>;
pub type Key = (u64, u64, u64, String);
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub phase: String,
    pub index: usize,
    pub motion: Value,
    pub pose: Value,
    pub cells: Cells,
}
#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
enum Event {
    Start {
        version: u8,
        planner: u8,
        binding: Value,
        existing: Cells,
        stock: Vec<u32>,
        build: Vec<Step>,
        first: Key,
        scene: Vec<u8>,
    },
    Remove {
        plan: Vec<Step>,
        stock: Vec<u32>,
        targets: Cells,
    },
    Pending {
        seq: usize,
        step: Step,
        before: Key,
        stock: Vec<u32>,
    },
    Confirmed {
        seq: usize,
        after: Key,
        stock: Vec<u32>,
    },
    Checkpoint {
        seq: usize,
        scene: Vec<u8>,
        stock: Vec<u32>,
        gather: bool,
    },
    Halted {
        seq: usize,
    },
    Closed {
        stock: Vec<u32>,
    },
}
fn valid(s: &[u32]) -> bool {
    !s.is_empty() && s.len() <= 10 && s.iter().all(|n| (1..=STACK).contains(n))
}
fn io(e: impl std::fmt::Display) -> String {
    format!("作业记录不可用：{e}")
}
fn line(f: &mut File, e: &Event) -> Result<(), String> {
    serde_json::to_writer(&mut *f, e).map_err(io)?;
    f.write_all(b"\n").and_then(|_| f.sync_data()).map_err(io)
}
#[derive(Default)]
struct State {
    seq: usize,
    pending: Option<Key>,
    stock: Vec<u32>,
    owned: Cells,
    removed: usize,
    base: Vec<u32>,
    closed: bool,
    scene: Vec<u8>,
}
impl State {
    fn check(&self, step: &Step, pre: &Key, stock: &[u32]) -> Result<(), String> {
        if self.closed
            || self.pending.is_some()
            || stock != self.stock
            || !valid(stock)
            || !matches!(pre.3.as_str(), "StrictDecoded" | "Unverified")
        {
            return Err("库存、前帧或待决状态不符".into());
        }
        let allowed = if step.phase == "build" {
            self.owned.is_disjoint(&step.cells)
        } else {
            step.cells.is_subset(&self.owned)
        };
        if !allowed {
            return Err("无未消费放置记录或重复放置".into());
        }
        Ok(())
    }
    fn commit(&mut self, step: &Step, after: &Key, stock: &[u32], fly: bool) -> Result<(), String> {
        let pre = self.pending.as_ref().ok_or("孤立确认")?;
        if pre.0 != after.0
            || pre.1 >= after.1
            || pre.2 >= after.2
            || pre.3 != after.3
            || stock.len() != self.stock.len()
            || !valid(stock)
        {
            return Err("确认帧或数量无效".into());
        }
        let delta: Vec<_> = stock
            .iter()
            .zip(&self.stock)
            .map(|(&a, &b)| a as i32 - b as i32)
            .collect();
        let n = step.cells.len() as i32;
        let sum = delta.iter().sum::<i32>();
        let build = step.phase == "build";
        let ok = if build {
            sum == -n && delta.iter().filter(|&&x| x != 0).count() == usize::from(n != 0)
        } else if fly {
            sum == n && delta.iter().all(|&d| d >= 0)
        } else {
            delta.iter().all(|&d| d >= 0)
                && stock.iter().sum::<u32>()
                    <= self.base.iter().sum::<u32>() + self.removed as u32 + n as u32
        };
        if !ok {
            return Err(format!("库存变化与目标不符：{delta:?}"));
        }
        if build {
            self.owned.extend(&step.cells);
        } else {
            for c in &step.cells {
                self.owned.remove(c);
            }
            self.removed += step.cells.len();
        }
        self.scene.clear();
        self.seq += 1;
        self.pending = None;
        self.stock = stock.to_vec();
        Ok(())
    }
}
pub struct Record {
    file: File,
    plan: Vec<Step>,
    state: State,
    fly: bool,
    pub existing: Cells,
    pub targets: Cells,
    pub build_len: usize,
}
impl Record {
    pub fn new_file(path: &Path) -> Result<File, String> {
        let f = File::create_new(path).map_err(io)?;
        f.try_lock().map_err(io)?;
        Ok(f)
    }
    pub fn start(
        mut file: File,
        header: Header,
        first: Key,
        scene: Vec<u8>,
    ) -> Result<Self, String> {
        let Header {
            binding,
            existing,
            stock,
            build,
            fly,
        } = header;
        let event = Event::Start {
            version: 2,
            planner: 1,
            binding,
            existing: existing.clone(),
            stock: stock.clone(),
            build: build.clone(),
            first,
            scene: scene.clone(),
        };
        line(&mut file, &event)?;
        Ok(Self {
            file,
            build_len: build.len(),
            plan: build,
            state: State {
                scene,
                stock,
                ..Default::default()
            },
            fly,
            existing,
            targets: Cells::new(),
        })
    }
    pub fn resume(
        path: &Path,
        binding: &Value,
        fly: bool,
        make: impl FnOnce(&Cells) -> Result<Vec<Step>, String>,
        down: impl Fn(&Cells) -> Result<Vec<Step>, String>,
    ) -> Result<Self, String> {
        let mut file = File::options()
            .read(true)
            .append(true)
            .open(path)
            .map_err(io)?;
        file.try_lock().map_err(io)?;
        let mut content = String::new();
        file.read_to_string(&mut content).map_err(io)?;
        if !content.ends_with('\n') {
            return Err("记录截断".into());
        }
        let mut lines = content
            .lines()
            .map(|l| serde_json::from_str::<Event>(l).map_err(io));
        let Some(Event::Start {
            version: 2,
            planner: 1,
            binding: b,
            existing,
            stock,
            build,
            first,
            scene,
        }) = lines.next().transpose()?
        else {
            return Err("不是 v2 作业记录".into());
        };
        if b != *binding
            || !valid(&stock)
            || scene.is_empty()
            || first.3.is_empty()
            || make(&existing)? != build
        {
            return Err("场地、蓝图、库存、标定或计划不符".into());
        }
        let mut r = Self {
            file,
            build_len: build.len(),
            plan: build,
            state: State {
                scene,
                stock,
                ..Default::default()
            },
            fly,
            existing,
            targets: Cells::new(),
        };
        for e in lines {
            match e? {
                Event::Remove {
                    plan,
                    stock,
                    targets,
                } if down(&targets)? == plan => r.add_remove(plan, targets, stock, false)?,
                Event::Pending {
                    seq,
                    step,
                    before,
                    stock,
                } if seq == r.state.seq && r.plan.get(seq) == Some(&step) => {
                    r.state.check(&step, &before, &stock)?;
                    r.state.pending = Some(before);
                }
                Event::Confirmed { seq, after, stock } if seq == r.state.seq => {
                    r.state
                        .commit(r.plan.get(seq).ok_or("确认越界")?, &after, &stock, fly)?;
                }
                Event::Halted { seq } if seq == r.state.seq => {}
                Event::Checkpoint {
                    seq,
                    scene,
                    stock,
                    gather,
                } if seq == r.state.seq => r.checkpoint(scene, &stock, gather, false)?,
                Event::Closed { .. } => return Err("记录已关闭，不可重复消费".into()),
                _ => return Err("记录断序、重复或计划不符".into()),
            }
        }
        if r.state.pending.is_some() {
            return Err("存在待决动作，不能推定已放置或重发，请人工复核".into());
        }
        Ok(r)
    }
    pub fn add_remove(
        &mut self,
        plan: Vec<Step>,
        targets: Cells,
        stock: Vec<u32>,
        write: bool,
    ) -> Result<(), String> {
        if self.state.seq != self.build_len
            || self.state.pending.is_some()
            || !self.targets.is_empty()
            || targets.is_empty()
            || !targets.is_subset(&self.state.owned)
            || !valid(&stock)
            || stock.len() != self.state.stock.len()
            || plan
                .iter()
                .flat_map(|s| s.cells.iter().copied())
                .collect::<Cells>()
                != targets
        {
            return Err("拆除计划超出已确认记录".into());
        }
        if write {
            line(
                &mut self.file,
                &Event::Remove {
                    plan: plan.clone(),
                    targets: targets.clone(),
                    stock: stock.clone(),
                },
            )?;
        }
        self.state.base = stock.clone();
        self.state.stock = stock;
        self.targets = targets;
        self.plan.extend(plan);
        Ok(())
    }
    pub(crate) fn has_pending(&self) -> bool {
        self.state.pending.is_some()
    }
    pub fn gathering(&self) -> bool {
        !self.fly && !self.targets.is_empty() && self.state.seq == self.plan.len()
    }
    pub fn checkpoint(
        &mut self,
        scene: Vec<u8>,
        stock: &[u32],
        gather: bool,
        write: bool,
    ) -> Result<(), String> {
        if self.state.closed {
            return Ok(());
        }
        if self.state.pending.is_some()
            || scene.len() != 96
            || gather != self.gathering()
            || (!gather && stock != self.stock())
            || !valid(stock)
            || stock.len() != self.stock().len()
            || gather
                && (stock.iter().zip(self.stock()).any(|(x, y)| x < y)
                    || stock.iter().sum::<u32>()
                        > self.state.base.iter().sum::<u32>() + self.state.removed as u32)
        {
            return Err("断点库存、场景或阶段无效".into());
        }
        if write {
            line(
                &mut self.file,
                &Event::Checkpoint {
                    seq: self.state.seq,
                    scene: scene.clone(),
                    stock: stock.to_vec(),
                    gather,
                },
            )?;
        }
        self.state.scene = scene;
        self.state.stock = stock.to_vec();
        Ok(())
    }
    pub fn halted(&mut self) -> Result<(), String> {
        if self.state.closed {
            return Ok(());
        }
        line(
            &mut self.file,
            &Event::Halted {
                seq: self.state.seq,
            },
        )
    }
    pub fn relocate(&self, scene: &[u8]) -> Result<(), String> {
        let old = &self.state.scene;
        if scene.len() != 96
            || old.len() != 96
            || scene
                .iter()
                .zip(old)
                .filter(|(a, b)| a.abs_diff(**b) > 24)
                .count()
                > 8
            || old.iter().max().unwrap() - old.iter().min().unwrap() < 32
        {
            return Err("缺可信断点或现场画面与记录不符，禁止续做".into());
        }
        Ok(())
    }
    pub fn next(&self) -> usize {
        self.state.seq
            - if self.targets.is_empty() {
                0
            } else {
                self.build_len
            }
    }
    pub fn stock(&self) -> &[u32] {
        &self.state.stock
    }
    pub fn owned(&self) -> &Cells {
        &self.state.owned
    }
    pub fn pending(
        &mut self,
        cells: &[Cell],
        remove: bool,
        before: Key,
        stock: &[u32],
    ) -> Result<(), String> {
        let seq = self.state.seq;
        let step = self.plan.get(seq).ok_or("超出作业范围")?;
        if (step.phase == "demolish") != remove
            || step.cells.len() != cells.len()
            || cells
                .iter()
                .any(|c| !step.cells.contains(c) || self.existing.contains(c))
        {
            return Err("执行目标与计划不符".into());
        }
        self.state.check(step, &before, stock)?;
        line(
            &mut self.file,
            &Event::Pending {
                seq,
                step: step.clone(),
                before: before.clone(),
                stock: stock.to_vec(),
            },
        )?;
        self.state.pending = Some(before);
        Ok(())
    }
    pub fn confirm(&mut self, after: Key, stock: Vec<u32>) -> Result<(), String> {
        let seq = self.state.seq;
        self.state
            .commit(self.plan.get(seq).ok_or("越界")?, &after, &stock, self.fly)?;
        line(&mut self.file, &Event::Confirmed { seq, after, stock })
    }
    pub fn balance(&self, stock: &[u32]) -> Result<(), String> {
        crate::run::gathered(&self.state.base, stock, self.state.removed as u32)
    }
    pub fn finish(&mut self, stock: &[u32]) -> Result<(), String> {
        if self.state.seq != self.plan.len() || self.state.pending.is_some() {
            return Err("未完成拆除".into());
        }
        self.balance(stock)?;
        line(
            &mut self.file,
            &Event::Closed {
                stock: stock.to_vec(),
            },
        )?;
        self.state.closed = true;
        Ok(())
    }
}
pub struct Header {
    pub binding: Value,
    pub existing: Cells,
    pub stock: Vec<u32>,
    pub build: Vec<Step>,
    pub fly: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn phase_cuts_and_inventory() {
        for fly in [true, false] {
            for n in 1..=5 {
                let mut state = State {
                    stock: vec![10],
                    ..Default::default()
                };
                let key = |i| (1, i, 100 * i, "StrictDecoded".into());
                for remove in [false, true] {
                    if remove {
                        state.base = state.stock.clone();
                    }
                    for i in 0..n {
                        let step = Step {
                            phase: if remove { "demolish" } else { "build" }.into(),
                            index: i,
                            motion: Value::Null,
                            pose: Value::Null,
                            cells: Cells::from([Cell {
                                x: i as i32,
                                y: 0,
                                z: 0,
                            }]),
                        };
                        let next = if remove {
                            state.stock[0] + 1
                        } else {
                            state.stock[0] - 1
                        };
                        assert!(state.commit(&step, &key(3), &[next], fly).is_err());
                        state.check(&step, &key(1), &state.stock).unwrap();
                        state.pending = Some(key(1));
                        assert!(state.check(&step, &key(1), &state.stock).is_err());
                        state.commit(&step, &key(3), &[next], fly).unwrap();
                        assert!(state.check(&step, &key(5), &state.stock).is_err());
                    }
                }
                assert_eq!(state.seq, 2 * n);
                assert_eq!(state.removed, n);
                assert!(state.owned.is_empty());
            }
        }
    }
}
