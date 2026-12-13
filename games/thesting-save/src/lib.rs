// SPDX-License-Identifier: MIT
//! The Sting!'s saved games (`Savegame/gameNNN.json`, the original's `Savegame\gameNNN.gam`):
//! every value read, named and written back.
//!
//! The original's file is a chain of chunks: a tag of four letters, the length (big-endian) and
//! the contents, padded to four bytes, which begin with the version of their form. `GAME` and
//! `EOF ` are empty. `INFO` is what the list of saved games shows, `HEAD` the player's state,
//! an `OBJ ` each of the world's objects that can change, `CAM ` the camera. All five builds
//! write the same form. How each value was found: docs/RESEARCH.md, "Saved games".
//!
//! The plans of burglaries ([`plan`]) are files of the same kind beside it.
//!
//! [`Save::from_bytes`] takes nothing it does not know: a file with anything else in it is an
//! error, never a loss.

pub mod charset;
pub mod json;
pub mod names;
pub mod picture;
pub mod plan;

/// The versions of the chunks' forms.
const INFO: u32 = 1;
const HEAD: u32 = 4;
const OBJECT: u32 = 1;
const CAMERA: u32 = 1;
const CONDITION: u32 = 6;
const OPTIONS: u32 = 9;

/// The getaway car in a reference to an object: it is put into the world when it is needed (others:
/// their number in the world, 0 none).
pub const CAR: u32 = 12_345_678;

/// The burglaries there are.
pub const BURGLARIES: usize = 18;

pub type Error = String;

/// A saved game.
#[derive(Debug, Clone, PartialEq)]
pub struct Save {
    /// The name the player gave it and, on a second line, when it was saved.
    pub title: Vec<u8>,
    /// 256 × 256 pixels, a byte of grey each.
    pub picture: Option<Vec<u8>>,
    pub game: Game,
    pub objects: Vec<Object>,
    pub camera: Camera,
}

/// The player's state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Game {
    /// The time of day in milliseconds.
    pub clock: i32,
    pub money: i32,
    /// The chapter of the story: which burglaries there are, which objects and people.
    pub level: i32,
    /// Which burglaries are done.
    pub burglaries: [bool; BURGLARIES],
    /// The people who can be taken along (objects).
    pub accomplices: Vec<u32>,
    /// The player's cars (models of the world).
    pub cars: Vec<u32>,
    /// The number the next thing in the inventory gets.
    pub next_item: i32,
    pub inventory: Vec<Item>,
}

/// A thing in the inventory.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub number: i32,
    /// The model of the world it is.
    pub model: u32,
    pub options: Options,
    pub condition: Condition,
    /// The player's share of it when it is sold (1: all), and the accomplices': their shares,
    /// and who they are (objects, 0 none).
    pub share: f32,
    pub shares: [(f32, u32); 3],
}

/// What an object is (the developers' names for its type, its properties and its state are the
/// ones of the editor that is still in the program).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Item,
    Loot,
    Tool,
    /// "Immobilie": what stays where it is, cupboards and alarm systems.
    Immobile,
    /// People with abilities; others; those of cut scenes.
    CharacterA,
    CharacterB,
    CharacterC,
    Door,
    Window,
    Car,
}

impl Kind {
    pub const ALL: [Kind; 10] = [
        Kind::Item,
        Kind::Loot,
        Kind::Tool,
        Kind::Immobile,
        Kind::CharacterA,
        Kind::CharacterB,
        Kind::CharacterC,
        Kind::Door,
        Kind::Window,
        Kind::Car,
    ];
}

/// The properties of a thing in the inventory, as its model had them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Options {
    pub name: Vec<u8>,
    /// From which chapter on it is there.
    pub story: i32,
    pub clickable: bool,
    pub process_when_visible: bool,
    pub process_always: bool,
    /// In units of 100 kg.
    pub weight: f32,
    /// Loot's and tools' price.
    pub value: f32,
    pub tool: Option<Tool>,
}

/// What a tool can do.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tool {
    pub alarm_systems: f32,
    pub pick_locks: f32,
    pub pick_safes: f32,
    pub strength: f32,
    pub volume: f32,
    /// It leaves damage.
    pub damaging: bool,
    /// How well it works on glass, wood, steel and high tech, and how loud it is there.
    pub applicability: [f32; 4],
    pub noise: [f32; 4],
}

/// An object's state, by its kind.
#[derive(Debug, Clone, PartialEq)]
pub enum Condition {
    /// Items, loot, cars.
    Nothing(Kind),
    /// A tool's: how much of it is left.
    Tool(f32),
    Immobile {
        open: bool,
        active: bool,
        locked: bool,
    },
    Character(Vec<Dialog>, Abilities),
    /// The kinds B and C.
    Other(Kind, Vec<Dialog>),
    /// Doors and windows.
    Opening {
        kind: Kind,
        open: bool,
        locked: bool,
    },
}

impl Condition {
    pub fn kind(&self) -> Kind {
        match self {
            Condition::Nothing(k) | Condition::Other(k, _) => *k,
            Condition::Opening { kind, .. } => *kind,
            Condition::Tool(_) => Kind::Tool,
            Condition::Immobile { .. } => Kind::Immobile,
            Condition::Character(..) => Kind::CharacterA,
        }
    }
}

/// What one can talk about with someone.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Dialog {
    /// It can be chosen now, and it stays after it was.
    pub active: bool,
    pub always: bool,
    /// The texts: what the player says, and the answer.
    pub question: Vec<u8>,
    pub answer: Vec<u8>,
    /// The numbers of this person's dialogs that are there once this one was had, those that are
    /// not any more, and those that stay or do not.
    pub on: Vec<u8>,
    pub off: Vec<u8>,
    pub always_on: Vec<u8>,
    pub always_off: Vec<u8>,
    /// The chapter it belongs to, how cool it needs the player to be, what it sets off.
    pub story: i32,
    pub coolness: i32,
    pub event: i32,
}

/// A person's abilities (0 to 1, the weight in kilograms).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Abilities {
    pub age: i32,
    pub skillfulness: f32,
    pub alarm_systems: f32,
    pub weight: f32,
    pub pick_locks: f32,
    pub pick_safes: f32,
    pub fighting: f32,
    pub strength: f32,
    pub crime_records: f32,
    pub coolness: f32,
}

/// An object of the world.
#[derive(Debug, Clone, PartialEq)]
pub struct Object {
    pub number: u32,
    pub position: [f32; 3],
    /// In radians.
    pub heading: f32,
    /// Not shown; not there before a later chapter; taken away.
    pub hidden: bool,
    pub later: bool,
    pub gone: bool,
    /// Its tasks are gone through.
    pub active: bool,
    /// The scripts' eight flags of its own, as bits.
    pub flags: u32,
    /// The lists of tasks it has left for the one it is in, outermost first: where it was in each,
    /// and by which of the list's exits it went.
    pub left: Vec<(Task, i32)>,
    pub task: Task,
    pub condition: Condition,
}

/// Where an object is in a list of tasks, and what led it there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Task {
    /// When the task began (the clock).
    pub since: i32,
    /// Their places in the list, -1 none.
    pub current: i32,
    pub default: i32,
    /// What was done (-1 nothing), to whom or what, by whom, and with which thing of the
    /// inventory (its number and model, 0 none).
    pub action: i32,
    pub target: u32,
    pub actor: u32,
    pub item: (i32, u32),
}

impl Default for Task {
    fn default() -> Task {
        Task {
            since: 0,
            current: 0,
            default: -1,
            action: -1,
            target: 0,
            actor: 0,
            item: (0, 0),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Camera {
    pub position: [f32; 3],
    pub looks_at: [f32; 3],
    pub direction: [f32; 3],
    /// Where it stands from what it looks at, before the zoom.
    pub offset: [f32; 3],
    pub zoom: f32,
}

// --- Reading --------------------------------------------------------------------------------------

/// The contents of a chunk.
struct In<'a> {
    data: &'a [u8],
    at: usize,
    what: &'static str,
}

impl<'a> In<'a> {
    fn bytes(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let b = self
            .at
            .checked_add(n)
            .and_then(|e| self.data.get(self.at..e));
        let b = b.ok_or_else(|| format!("{}: ends too early", self.what))?;
        self.at += n;
        Ok(b)
    }
    fn word(&mut self) -> Result<u32, Error> {
        Ok(u32::from_le_bytes(self.bytes(4)?.try_into().expect("4")))
    }
    fn int(&mut self) -> Result<i32, Error> {
        Ok(self.word()? as i32)
    }
    fn float(&mut self) -> Result<f32, Error> {
        Ok(f32::from_bits(self.word()?))
    }
    fn three(&mut self) -> Result<[f32; 3], Error> {
        Ok([self.float()?, self.float()?, self.float()?])
    }
    fn four(&mut self) -> Result<[f32; 4], Error> {
        Ok([self.float()?, self.float()?, self.float()?, self.float()?])
    }
    fn yes(&mut self) -> Result<bool, Error> {
        match self.word()? {
            0 => Ok(false),
            u32::MAX => Ok(true),
            n => Err(format!("{}: {n:#x} for yes or no", self.what)),
        }
    }
    fn is(&mut self, want: u32, of: &str) -> Result<(), Error> {
        match self.word()? {
            n if n == want => Ok(()),
            n => Err(format!("{}: {of} {n}, not {want}", self.what)),
        }
    }
    fn count(&mut self) -> Result<usize, Error> {
        let n = self.word()? as usize;
        // (Each takes a word at least.)
        if n > self.data.len() / 4 {
            return Err(format!("{}: a count of {n}", self.what));
        }
        Ok(n)
    }
    /// A text: ended by a zero, padded with zeros.
    fn text(&mut self) -> Result<Vec<u8>, Error> {
        let rest = &self.data[self.at..];
        let n = rest.iter().position(|&b| b == 0);
        let n = n.ok_or_else(|| format!("{}: a text without an end", self.what))?;
        let all = self.bytes((n + 1).next_multiple_of(4))?;
        if all[n..].iter().any(|&b| b != 0) {
            return Err(format!("{}: something after a text", self.what));
        }
        Ok(all[..n].to_vec())
    }
    /// The next chunk, which must be `tag`.
    fn chunk(&mut self, tag: &[u8; 4], what: &'static str) -> Result<In<'a>, Error> {
        let t = self.bytes(4)?;
        if t != tag {
            return Err(format!(
                "{}: {:?} where {what} should be",
                self.what,
                String::from_utf8_lossy(t)
            ));
        }
        let n = u32::from_be_bytes(self.bytes(4)?.try_into().expect("4"));
        let data = self.bytes(n as usize)?;
        Ok(In { data, at: 0, what })
    }
    fn end(&self) -> Result<(), Error> {
        match self.data.len() - self.at {
            0 => Ok(()),
            n => Err(format!("{}: {n} bytes more than known", self.what)),
        }
    }

    fn kind(&mut self) -> Result<Kind, Error> {
        let n = self.word()?;
        let kind = Kind::ALL.get(n as usize).copied();
        kind.ok_or_else(|| format!("{}: of kind {n}", self.what))
    }

    fn dialogs(&mut self) -> Result<Vec<Dialog>, Error> {
        (0..self.count()?)
            .map(|_| {
                Ok(Dialog {
                    active: self.yes()?,
                    question: self.text()?,
                    answer: self.text()?,
                    off: self.text()?,
                    on: self.text()?,
                    always_off: self.text()?,
                    always_on: self.text()?,
                    always: self.yes()?,
                    story: self.int()?,
                    coolness: self.int()?,
                    event: self.int()?,
                })
            })
            .collect()
    }

    /// The `COND` chunk of an object of this kind.
    fn condition(&mut self, kind: Kind) -> Result<Condition, Error> {
        let mut c = self.chunk(b"COND", "an object's state")?;
        c.is(CONDITION, "version")?;
        let condition = match kind {
            Kind::Item | Kind::Loot | Kind::Car => Condition::Nothing(kind),
            Kind::Tool => Condition::Tool(c.float()?),
            Kind::Immobile => {
                let (open, active) = (c.yes()?, c.yes()?);
                c.is(0, "a value never set")?;
                let locked = c.yes()?;
                Condition::Immobile {
                    open,
                    active,
                    locked,
                }
            }
            Kind::CharacterA => Condition::Character(
                c.dialogs()?,
                Abilities {
                    age: c.int()?,
                    skillfulness: c.float()?,
                    alarm_systems: c.float()?,
                    weight: c.float()?,
                    pick_locks: c.float()?,
                    pick_safes: c.float()?,
                    fighting: c.float()?,
                    strength: c.float()?,
                    crime_records: c.float()?,
                    coolness: c.float()?,
                },
            ),
            Kind::CharacterB | Kind::CharacterC => Condition::Other(kind, c.dialogs()?),
            Kind::Door | Kind::Window => {
                let (open, locked) = (c.yes()?, c.yes()?);
                c.is(0, "a value never set")?;
                Condition::Opening { kind, open, locked }
            }
        };
        c.end()?;
        Ok(condition)
    }

    /// The `OPTS` chunk of a thing in the inventory: its kind too.
    fn options(&mut self) -> Result<(Kind, Options), Error> {
        let mut c = self.chunk(b"OPTS", "a thing's properties")?;
        c.is(OPTIONS, "version")?;
        let name = c.text()?;
        let kind = c.kind()?;
        let mut o = Options {
            name,
            story: c.int()?,
            clickable: c.yes()?,
            process_when_visible: c.yes()?,
            process_always: c.yes()?,
            weight: c.float()?,
            ..Options::default()
        };
        match kind {
            Kind::Item => {}
            Kind::Loot => o.value = c.float()?,
            Kind::Tool => {
                o.value = c.float()?;
                o.tool = Some(Tool {
                    alarm_systems: c.float()?,
                    pick_locks: c.float()?,
                    pick_safes: c.float()?,
                    strength: c.float()?,
                    volume: c.float()?,
                    damaging: c.yes()?,
                    applicability: c.four()?,
                    noise: c.four()?,
                });
            }
            _ => return Err(format!("the inventory: a thing of the kind {kind:?}")),
        }
        c.end()?;
        Ok((kind, o))
    }

    fn task(&mut self) -> Result<Task, Error> {
        Ok(Task {
            since: self.int()?,
            current: self.int()?,
            default: self.int()?,
            action: self.int()?,
            target: self.word()?,
            actor: self.word()?,
            item: (self.int()?, self.word()?),
        })
    }

    fn object(&mut self) -> Result<Object, Error> {
        self.is(OBJECT, "version")?;
        let number = self.word()?;
        let kind = self.kind()?;
        let position = self.three()?;
        let heading = self.float()?;
        let bits = self.word()?;
        if bits & !0xe != 0 {
            return Err(format!("object {number}: {bits:#x} in what hides it"));
        }
        let (active, flags) = (self.yes()?, self.word()?);
        let left = (0..self.count()?)
            .map(|_| Ok((self.task()?, self.int()?)))
            .collect::<Result<_, Error>>()?;
        let o = Object {
            number,
            position,
            heading,
            hidden: bits & 2 != 0,
            later: bits & 4 != 0,
            gone: bits & 8 != 0,
            active,
            flags,
            left,
            task: self.task()?,
            condition: self.condition(kind)?,
        };
        self.end()?;
        Ok(o)
    }

    /// The `INFO` chunk: the name, and the picture if there is one.
    fn info(&mut self) -> Result<(Vec<u8>, Option<Vec<u8>>), Error> {
        let mut c = self.chunk(b"INFO", "its name and picture")?;
        c.is(INFO, "version")?;
        let title = c.text()?;
        let picture = if c.data.len() - c.at == 4 {
            c.is(0, "a picture")?;
            None
        } else {
            if c.bytes(4)? != b"PREV" {
                return Err("its picture: not marked as one".into());
            }
            Some(c.bytes(picture::LEN)?.to_vec())
        };
        c.end()?;
        Ok((title, picture))
    }

    fn game(&mut self) -> Result<Game, Error> {
        self.is(HEAD, "version")?;
        let mut g = Game {
            clock: self.int()?,
            money: self.int()?,
            level: self.int()?,
            ..Game::default()
        };
        for b in &mut g.burglaries {
            *b = self.yes()?;
        }
        let words = |s: &mut Self| -> Result<Vec<u32>, Error> {
            (0..s.count()?).map(|_| s.word()).collect()
        };
        g.accomplices = words(self)?;
        g.cars = words(self)?;
        let n = self.count()?;
        g.next_item = self.int()?;
        for _ in 0..n {
            let (number, model) = (self.int()?, self.word()?);
            let (kind, options) = self.options()?;
            let condition = self.condition(kind)?;
            let share = self.float()?;
            let mut shares = [(0.0, 0); 3];
            for s in &mut shares {
                *s = (self.float()?, self.word()?);
            }
            g.inventory.push(Item {
                number,
                model,
                options,
                condition,
                share,
                shares,
            });
        }
        self.end()?;
        Ok(g)
    }
}

impl Save {
    /// The original's file.
    pub fn from_bytes(data: &[u8]) -> Result<Save, Error> {
        let mut f = In {
            data,
            at: 0,
            what: "the saved game",
        };
        f.chunk(b"GAME", "its begin")?.end()?;
        let (title, picture) = f.info()?;
        let game = f.chunk(b"HEAD", "the player's state")?.game()?;
        let mut objects = Vec::new();
        while f.data[f.at..].starts_with(b"OBJ ") {
            objects.push(f.chunk(b"OBJ ", "an object")?.object()?);
        }
        let mut c = f.chunk(b"CAM ", "the camera")?;
        c.is(CAMERA, "version")?;
        let camera = Camera {
            position: c.three()?,
            looks_at: c.three()?,
            direction: c.three()?,
            offset: c.three()?,
            zoom: c.float()?,
        };
        c.end()?;
        f.chunk(b"EOF ", "its end")?.end()?;
        f.end()?;
        Ok(Save {
            title,
            picture,
            game,
            objects,
            camera,
        })
    }
}

// --- Writing --------------------------------------------------------------------------------------

#[derive(Default)]
struct Out(Vec<u8>);

impl Out {
    fn word(&mut self, n: u32) {
        self.0.extend_from_slice(&n.to_le_bytes());
    }
    fn int(&mut self, n: i32) {
        self.word(n as u32);
    }
    fn floats(&mut self, all: &[f32]) {
        for f in all {
            self.word(f.to_bits());
        }
    }
    fn yes(&mut self, all: &[bool]) {
        for &b in all {
            self.word(if b { u32::MAX } else { 0 });
        }
    }
    fn text(&mut self, t: &[u8]) {
        self.0.extend_from_slice(t);
        let n = (t.len() + 1).next_multiple_of(4) - t.len();
        self.0.extend(std::iter::repeat_n(0, n));
    }
    fn chunk(&mut self, tag: &[u8; 4], fill: impl FnOnce(&mut Out)) {
        self.0.extend_from_slice(tag);
        let at = self.0.len();
        self.word(0);
        fill(self);
        let n = (self.0.len() - at - 4) as u32;
        self.0[at..at + 4].copy_from_slice(&n.to_be_bytes());
    }

    fn info(&mut self, title: &[u8], picture: Option<&[u8]>) {
        self.chunk(b"INFO", |o| {
            o.word(INFO);
            o.text(title);
            match picture {
                Some(p) => {
                    o.0.extend_from_slice(b"PREV");
                    o.0.extend_from_slice(p);
                }
                None => o.word(0),
            }
        });
    }

    fn dialogs(&mut self, all: &[Dialog]) {
        self.word(all.len() as u32);
        for d in all {
            self.yes(&[d.active]);
            for t in [
                &d.question,
                &d.answer,
                &d.off,
                &d.on,
                &d.always_off,
                &d.always_on,
            ] {
                self.text(t);
            }
            self.yes(&[d.always]);
            self.int(d.story);
            self.int(d.coolness);
            self.int(d.event);
        }
    }

    fn condition(&mut self, c: &Condition) {
        self.chunk(b"COND", |o| {
            o.word(CONDITION);
            match c {
                Condition::Nothing(_) => {}
                Condition::Tool(left) => o.floats(&[*left]),
                Condition::Immobile {
                    open,
                    active,
                    locked,
                } => {
                    o.yes(&[*open, *active]);
                    o.word(0);
                    o.yes(&[*locked]);
                }
                Condition::Character(dialogs, a) => {
                    o.dialogs(dialogs);
                    o.int(a.age);
                    o.floats(&[
                        a.skillfulness,
                        a.alarm_systems,
                        a.weight,
                        a.pick_locks,
                        a.pick_safes,
                        a.fighting,
                        a.strength,
                        a.crime_records,
                        a.coolness,
                    ]);
                }
                Condition::Other(_, dialogs) => o.dialogs(dialogs),
                Condition::Opening { open, locked, .. } => {
                    o.yes(&[*open, *locked]);
                    o.word(0);
                }
            }
        });
    }

    fn options(&mut self, kind: Kind, p: &Options) {
        self.chunk(b"OPTS", |o| {
            o.word(OPTIONS);
            o.text(&p.name);
            o.word(kind as u32);
            o.int(p.story);
            o.yes(&[p.clickable, p.process_when_visible, p.process_always]);
            o.floats(&[p.weight]);
            if kind != Kind::Item {
                o.floats(&[p.value]);
            }
            if kind == Kind::Tool {
                let t = p.tool.clone().unwrap_or_default();
                o.floats(&[
                    t.alarm_systems,
                    t.pick_locks,
                    t.pick_safes,
                    t.strength,
                    t.volume,
                ]);
                o.yes(&[t.damaging]);
                o.floats(&t.applicability);
                o.floats(&t.noise);
            }
        });
    }

    fn task(&mut self, t: &Task) {
        for n in [t.since, t.current, t.default, t.action] {
            self.int(n);
        }
        self.word(t.target);
        self.word(t.actor);
        self.int(t.item.0);
        self.word(t.item.1);
    }
}

impl Save {
    /// As the original's file.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut f = Out(Vec::with_capacity(0x10_0000));
        f.chunk(b"GAME", |_| {});
        f.info(&self.title, self.picture.as_deref());
        f.chunk(b"HEAD", |o| {
            let g = &self.game;
            o.word(HEAD);
            for n in [g.clock, g.money, g.level] {
                o.int(n);
            }
            o.yes(&g.burglaries);
            for list in [&g.accomplices, &g.cars] {
                o.word(list.len() as u32);
                list.iter().for_each(|&n| o.word(n));
            }
            o.word(g.inventory.len() as u32);
            o.int(g.next_item);
            for i in &g.inventory {
                o.int(i.number);
                o.word(i.model);
                o.options(i.condition.kind(), &i.options);
                o.condition(&i.condition);
                o.floats(&[i.share]);
                for (share, who) in i.shares {
                    o.floats(&[share]);
                    o.word(who);
                }
            }
        });
        for b in &self.objects {
            f.chunk(b"OBJ ", |o| {
                o.word(OBJECT);
                o.word(b.number);
                o.word(b.condition.kind() as u32);
                o.floats(&b.position);
                o.floats(&[b.heading]);
                let bits = [(b.hidden, 2), (b.later, 4), (b.gone, 8)];
                o.word(bits.iter().filter(|x| x.0).map(|x| x.1).sum());
                o.yes(&[b.active]);
                o.word(b.flags);
                o.word(b.left.len() as u32);
                for (task, exit) in &b.left {
                    o.task(task);
                    o.int(*exit);
                }
                o.task(&b.task);
                o.condition(&b.condition);
            });
        }
        f.chunk(b"CAM ", |o| {
            let c = &self.camera;
            o.word(CAMERA);
            for v in [c.position, c.looks_at, c.direction, c.offset] {
                o.floats(&v);
            }
            o.floats(&[c.zoom]);
        });
        f.chunk(b"EOF ", |_| {});
        f.0
    }
}

/// The name, and when it was saved as the game writes it: `(29/11/2026  06:18)`.
pub fn title_parts(title: &[u8]) -> (&[u8], Option<&[u8]>) {
    match title.iter().rposition(|&b| b == b'\n') {
        Some(i) => (&title[..i], Some(&title[i + 1..])),
        None => (title, None),
    }
}

/// Either of the two kinds of file, for whoever does not care which.
#[derive(Debug, Clone, PartialEq)]
pub enum File {
    Save(Save),
    Plan(plan::Plan),
}

impl File {
    /// Whether `data` begins as one of the original's files.
    pub fn is_original(data: &[u8]) -> bool {
        data.starts_with(b"GAME") || data.starts_with(b"BURG")
    }
    /// The original's file.
    pub fn from_bytes(data: &[u8]) -> Result<File, Error> {
        if data.starts_with(b"BURG") {
            plan::Plan::from_bytes(data).map(File::Plan)
        } else {
            Save::from_bytes(data).map(File::Save)
        }
    }
    pub fn to_bytes(&self) -> Vec<u8> {
        match self {
            File::Save(s) => s.to_bytes(),
            File::Plan(p) => p.to_bytes(),
        }
    }
    /// As JSON ([`json::export`]).
    pub fn export(&self, code_page: u16, name: &dyn Fn(u32) -> Option<String>) -> String {
        match self {
            File::Save(s) => json::export(s, code_page, name),
            File::Plan(p) => plan::export(p, code_page, name),
        }
    }
    /// From JSON, and the names in it that mean nothing.
    pub fn import(text: &str) -> Result<(File, Vec<String>), Error> {
        // (Which it is says its first value; a file that says nothing is told of as a save.)
        let quoted = format!("\"{}\"", plan::FORMAT);
        if text.contains(&quoted) && !text.contains(&format!("\"{}\"", json::FORMAT)) {
            plan::import(text).map(|(p, unknown)| (File::Plan(p), unknown))
        } else {
            json::import(text).map(|(s, unknown)| (File::Save(s), unknown))
        }
    }
}
