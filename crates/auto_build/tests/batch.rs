use auto_build::{
    air::{Fly, Sky},
    batch::{Budget, Leg, around_site, split},
    book::Book,
    plan::{Cell, Column},
    pouch::enough,
};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

type Cells = BTreeSet<Cell>;

const fn cell(x: i32, y: i32, z: i32) -> Cell {
    Cell { y, z, x }
}

fn block(w: i32, h: i32, d: i32) -> Cells {
    let columns = (0..d).flat_map(|z| (0..w).map(move |x| (x, z)));
    columns
        .flat_map(|(x, z)| (0..h).map(move |y| cell(x, y, z)))
        .collect()
}

struct Dice(u64);

impl Dice {
    fn roll(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// 从地面随机长出来的一团，满是洞眼和悬挑。
fn blob(seed: u64, n: usize, [w, h, d]: [i32; 3]) -> Cells {
    let mut dice = Dice(seed * 7919 + 13);
    let mut all = vec![cell(
        dice.roll(w as usize) as i32,
        0,
        dice.roll(d as usize) as i32,
    )];
    let mut cells: Cells = all.iter().copied().collect();
    while cells.len() < n {
        let mut c = all[dice.roll(all.len())];
        let by = [-1, 1][dice.roll(2)];
        *[&mut c.x, &mut c.y, &mut c.z][dice.roll(3)] += by;
        let inside = (0..w).contains(&c.x) && (0..h).contains(&c.y) && (0..d).contains(&c.z);
        if inside && cells.insert(c) {
            all.push(c);
        }
    }
    cells
}

fn full() -> Budget {
    Budget {
        stacks: vec![99; 10],
        energy: 75.0,
    }
}

fn tight() -> Budget {
    Budget {
        stacks: vec![40, 40],
        energy: 30.0,
    }
}

fn sky(blocks: Cells, start: Column) -> Sky {
    Sky::new(blocks, BTreeSet::new(), cell(start.0, 0, start.1))
}

/// 逐趟独立推演：每趟从出发格地面进场、回到原处，且恰好放下它说的那些，不重不漏。
fn assemble(mut blocks: Cells, legs: &[Leg], budget: &Budget) -> Cells {
    for leg in legs {
        let mut sky = sky(blocks.clone(), leg.start);
        for &step in &leg.steps {
            sky.apply(step).unwrap_or_else(|e| panic!("{step:?}：{e}"));
        }
        assert_eq!(sky.at, cell(leg.start.0, 0, leg.start.1));
        assert!(leg.energy() <= budget.energy + 0.1, "{}", leg.energy());
        enough(&budget.stacks, &leg.steps).unwrap();
        for &c in &leg.cells {
            assert!(blocks.insert(c), "{c:?} 放了两次");
        }
        assert_eq!(sky.blocks, blocks);
    }
    blocks
}

fn check(cells: &Cells, budget: &Budget) -> Vec<Leg> {
    let none = Cells::new();
    let legs = split(&none, cells, &none, &around_site(cells, &none), budget).unwrap();
    assert_eq!(&assemble(none, &legs, budget), cells);
    legs
}

#[test]
fn random_shapes_come_back_together() {
    for seed in 0..10 {
        for (n, room) in [(60, [6, 6, 6]), (150, [12, 4, 12]), (200, [8, 12, 8])] {
            let legs = check(&blob(seed, n, room), &tight());
            // 两格材料一趟最多 78 块。
            assert!(n <= 78 || legs.len() > 1);
        }
    }
}

/// 做到任意一步时断掉，从已确认的方块重新安排，仍能拼回原图。
///
/// 曾经失败：收工时退掉的几次放置属于更低的一段，回头没有补上。
#[test]
fn a_trip_cut_short_can_be_planned_again() {
    let none = Cells::new();
    for seed in 0..12 {
        let cells = blob(seed, 150, [9, 8, 9]);
        let legs = check(&cells, &tight());
        let mut dice = Dice(seed + 1);
        let n = dice.roll(legs.len());
        let have = assemble(none.clone(), &legs[..n], &tight());
        let mut sky = sky(have, legs[n].start);
        for &step in &legs[n].steps[..dice.roll(legs[n].steps.len())] {
            sky.apply(step).unwrap();
        }
        let starts = around_site(&cells, &none);
        let rest = split(&sky.blocks, &cells, &none, &starts, &tight()).unwrap();
        assert_eq!(assemble(sky.blocks, &rest, &tight()), cells);
    }
}

/// 反例：远侧屋檐没有依托，直接从远往近放会先放到空中；墙先放完又把它挡在外面。
#[test]
fn eaves_on_the_far_side_are_reached() {
    let mut cells = block(5, 5, 1);
    cells.extend((0..5).map(|x| cell(x, 4, 1)));
    cells.insert(cell(2, 1, 1));
    check(&cells, &full());
}

/// 反例：几块共用的站位先被占掉，中间留下一格再也放不进去。
#[test]
fn no_cell_is_walled_in() {
    let shell = |c: &Cell| c.x == 0 || c.x == 19 || c.z == 0 || c.z == 19;
    let hollow = block(20, 10, 20).into_iter().filter(shell).collect();
    check(&hollow, &full());
    // 留下的零头会逼得改用逐层的慢办法，要 7 趟。
    assert_eq!(check(&block(32, 5, 32), &full()).len(), 6);
}

/// 反例：两侧推进得太快，把落在后面的中间几列挡住，绕路吃掉能量，要 66 趟。
#[test]
fn the_middle_of_a_wide_site_stays_open() {
    let weak = Budget {
        energy: 22.0,
        ..full()
    };
    let legs = check(&block(60, 3, 60), &weak);
    assert!(legs.len() <= 62, "{} 趟", legs.len());
}

/// 吊在天花板下面的，要先把天花板接过去。
#[test]
fn hanging_blocks_wait_for_what_holds_them() {
    let mut cells = block(1, 9, 1);
    cells.extend((0..5).map(|x| cell(x, 8, 0)));
    cells.extend((3..8).map(|y| cell(4, y, 0)));
    check(&cells, &full());
}

#[test]
fn large_sites_split_quickly() {
    let cells = block(40, 10, 40);
    let legs = check(&cells, &full());
    assert!(legs.len() <= 22, "{} 趟", legs.len());
}

#[test]
fn obstacles_are_never_entered() {
    let cells = block(6, 3, 6);
    let tree: Cells = (0..12).map(|y| cell(3, y, -2)).collect();
    let starts = around_site(&cells, &tree);
    assert!(!starts.contains(&(3, -2)));
    let legs = split(&Cells::new(), &cells, &tree, &starts, &tight()).unwrap();
    let mut blocks = Cells::new();
    for leg in legs {
        let mut sky = Sky::new(blocks, tree.clone(), cell(leg.start.0, 0, leg.start.1));
        for step in leg.steps {
            sky.apply(step).unwrap();
        }
        blocks = sky.blocks;
    }
    assert_eq!(blocks, cells);
}

#[test]
fn hopeless_sites_are_refused() {
    let none = Cells::new();
    let ask = |have: &Cells, cells: &Cells, starts: &[Column], budget: &Budget| {
        split(have, cells, &none, starts, budget).unwrap_err()
    };
    let wall = block(3, 1, 1);
    let loose = Cells::from([cell(0, 0, 0), cell(5, 3, 0)]);
    assert!(ask(&none, &loose, &[(0, -2)], &full()).contains("悬空"));
    assert!(ask(&loose, &wall, &[(0, -2)], &full()).contains("不属于蓝图"));
    assert!(ask(&none, &wall, &[(0, 0)], &full()).contains("建筑里面"));
    assert!(ask(&none, &wall, &[], &full()).contains("出发格"));
    let empty = Budget {
        stacks: vec![1; 10],
        ..full()
    };
    assert!(ask(&none, &wall, &[(0, -2)], &empty).contains("随身栏"));
    let spent = Budget {
        energy: 0.0,
        ..full()
    };
    assert!(ask(&none, &wall, &[(0, -2)], &spent).contains("能量"));
    // 一趟飞不到再回来的，说明白，不给一份做不到的计划。
    let far = block(100, 1, 100);
    let weak = Budget {
        energy: 20.0,
        ..full()
    };
    assert!(ask(&none, &far, &[(0, -2)], &weak).contains("不够飞到"));
    assert_eq!(split(&wall, &wall, &none, &[(0, -2)], &full()), Ok(vec![]));
}

/// 每个测试一个目录，结束时删掉。
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("pokoloom-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn file(&self) -> PathBuf {
        self.0.join("progress.json")
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const BRICK: &str = "blk_brick";

fn started(path: &Path, cells: &Cells) -> (Book, Vec<Fly>) {
    let mut book = Book::create(path, BRICK, cells, None).unwrap();
    let legs = check(cells, &full());
    book.assign(&legs[0]).unwrap();
    let steps = book.begin(0, &Cells::new()).unwrap().1;
    (book, steps)
}

fn first_stamp(steps: &[Fly]) -> usize {
    let stamp = |s: &Fly| matches!(s, Fly::Stamp(..));
    steps.iter().position(stamp).unwrap()
}

/// 每确认一步就断电重开：记录始终等于画面确认过的那些，最后正好是整张图。
#[test]
fn progress_survives_a_restart_after_every_step() {
    let (dir, cells) = (Dir::new("restart"), block(4, 3, 3));
    let (mut book, steps) = started(&dir.file(), &cells);
    let start = book.trip().unwrap().start;
    let mut truth = sky(Cells::new(), start);
    for (i, &step) in steps.iter().enumerate() {
        // 还没确认的不算数，但要说明存疑。
        assert_eq!(book.have(), &truth.blocks);
        assert_eq!(book.doubt().is_empty(), !matches!(step, Fly::Stamp(..)));
        truth.apply(step).unwrap();
        book.confirm(i).unwrap();
        drop(book);
        // 上次断电留下的半份临时文件不碍事。
        fs::write(dir.0.join("progress.json.tmp"), "{\"check\":").unwrap();
        book = Book::open(&dir.file(), BRICK, &cells, None).unwrap();
        assert_eq!(book.trip().unwrap().next, i + 1);
    }
    assert!(book.complete() && book.have() == &cells && book.trips() == 1);
}

#[test]
fn damaged_progress_is_refused() {
    let (dir, cells) = (Dir::new("damage"), block(3, 2, 2));
    let path = dir.file();
    let (mut book, steps) = started(&path, &cells);
    for i in 0..=first_stamp(&steps) {
        book.confirm(i).unwrap();
    }
    let good = fs::read(&path).unwrap();
    let open = || Book::open(&path, BRICK, &cells, None);
    for len in 0..good.len() {
        fs::write(&path, &good[..len]).unwrap();
        assert!(open().is_err(), "截到 {len} 字节");
    }
    for i in 0..good.len() {
        for flip in [1, 2, 0x10] {
            let mut bad = good.clone();
            bad[i] ^= flip;
            fs::write(&path, &bad).unwrap();
            assert!(open().is_err(), "第 {i} 字节改了 {flip}");
        }
    }
    fs::write(&path, &good).unwrap();
    assert!(open().is_ok());
}

#[test]
fn another_blueprint_is_refused() {
    let (dir, cells) = (Dir::new("other"), block(3, 2, 2));
    drop(started(&dir.file(), &cells));
    let mut other = cells.clone();
    other.remove(&cell(2, 1, 1));
    let open = |material: &str, cells: &Cells, site| {
        Book::open(&dir.file(), material, cells, site).map(|_| ())
    };
    assert!(open(BRICK, &other, None).unwrap_err().contains("图纸变了"));
    other.insert(cell(3, 0, 0));
    assert!(open(BRICK, &other, None).unwrap_err().contains("图纸变了"));
    assert!(
        open("blk_stone", &cells, None)
            .unwrap_err()
            .contains("图纸变了")
    );
    assert!(
        open(BRICK, &cells, Some((1, 0)))
            .unwrap_err()
            .contains("--at")
    );
    assert!(open(BRICK, &cells, None).is_ok());
    // 旧进度不会被新建的盖掉。
    assert!(Book::create(&dir.file(), BRICK, &cells, None).is_err());
}

/// 放置后、确认前中断：不说清那几块在不在，就不安排下一趟。
#[test]
fn an_unconfirmed_stamp_must_be_looked_at() {
    let cells = block(4, 3, 3);
    let none = Cells::new();
    for placed in [true, false] {
        let dir = Dir::new(if placed { "placed" } else { "empty" });
        let (mut book, steps) = started(&dir.file(), &cells);
        let n = first_stamp(&steps);
        // 跳着记、重复记都不认。
        assert!(book.confirm(1).is_err());
        for i in 0..n {
            book.confirm(i).unwrap();
        }
        assert!(book.confirm(n - 1).is_err());
        let mut book = Book::open(&dir.file(), BRICK, &cells, None).unwrap();
        let doubt: Cells = book.doubt().into_iter().collect();
        assert!(!doubt.is_empty() && book.have().is_empty());
        let legs = check(&cells, &full());
        assert!(book.assign(&legs[0]).unwrap_err().contains("存疑"));
        assert!(book.begin(0, &none).is_err());
        book.settle(placed).unwrap();
        assert_eq!(book.have(), if placed { &doubt } else { &none });
        assert!(book.settle(placed).is_err());
        let starts = around_site(&cells, &none);
        let rest = split(book.have(), &cells, &none, &starts, &full()).unwrap();
        book.assign(&rest[0]).unwrap();
        let (sky, _) = book.begin(0, &none).unwrap();
        assert_eq!(&sky.blocks, book.have());
        assert_eq!(book.trips(), 2);
    }
}

/// 角色停在原处时可接着做：那几块不在就从原来那步，已经在就从后一步。
#[test]
fn a_trip_can_go_on_where_it_stopped() {
    let (cells, none) = (block(4, 3, 3), Cells::new());
    for placed in [0, 1] {
        let dir = Dir::new(&format!("on{placed}"));
        let (mut book, steps) = started(&dir.file(), &cells);
        let n = first_stamp(&steps);
        for i in 0..n {
            book.confirm(i).unwrap();
        }
        assert!(book.begin(n + 2, &none).is_err());
        assert!(book.begin(n - 1, &none).is_err());
        let (mut sky, steps) = book.begin(n + placed, &none).unwrap();
        for (i, &step) in steps.iter().enumerate().skip(n + placed) {
            sky.apply(step).unwrap();
            book.confirm(i).unwrap();
        }
        assert!(book.complete() && sky.blocks == cells && book.trips() == 1);
    }
}

/// 安排好之后现场多了障碍，起飞前就拒绝，也不算开过工。
#[test]
fn a_blocked_trip_never_takes_off() {
    let (dir, cells) = (Dir::new("blocked"), block(4, 3, 3));
    let mut book = Book::create(&dir.file(), BRICK, &cells, None).unwrap();
    let leg = check(&cells, &full()).remove(0);
    book.assign(&leg).unwrap();
    let mut sky = sky(Cells::new(), leg.start);
    let mut path = Cells::new();
    for &step in &leg.steps {
        sky.apply(step).unwrap();
        path.insert(sky.at);
    }
    path.remove(&cell(leg.start.0, 0, leg.start.1));
    assert!(book.begin(0, &path).unwrap_err().contains("障碍"));
    assert_eq!((book.trips(), book.trip().unwrap().begun), (0, false));
}
