// SPDX-License-Identifier: MIT
//! The plan of a burglary (`Savegame/CurrentPlans/planNNN.json`, `gameNNN_plans/` beside a saved
//! game; the original's `.pln`): who goes with which tools in which car, and what each of them
//! does when.
//!
//! The original's file is like a saved game's: `BURG` (empty), `INFO` with the name and the picture,
//! `HEAD` with the plan, `EOF `. In `HEAD` each person has a `TALI`, a list of tasks (`TASK`) and of
//! what makes the person leave it for another list (`DPND`), ended by `END `. What somebody
//! recorded are tasks only, of the kinds `do_nothing`, `stop_walking`, `walk_to` and `walk_and_do`;
//! the form is the one of all the objects' tasks in the world, and all of it is read.

use crate::json::{self, Doc, Reader, Writer, J, M};
use crate::{names, Error, In, Out, BURGLARIES};
use serde_json::Value as Json;

pub const FORMAT: &str = "thesting-plan";

/// The versions of the chunks' forms.
const HEAD: u32 = 2;
const DEPENDENCY: u32 = 3;

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// As a saved game's.
    pub title: Vec<u8>,
    pub picture: Option<Vec<u8>>,
    /// Which burglary (from 1 on).
    pub burglary: i32,
    /// How long it takes, in milliseconds.
    pub length: i32,
    /// The getaway car (a model of the world, 0 none).
    pub car: u32,
    /// Matt first.
    pub people: Vec<Person>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Person {
    /// An object of the world.
    pub number: u32,
    /// The one the planning menu has chosen.
    pub chosen: bool,
    /// The share of the loot (all of them together: 1).
    pub share: f32,
    /// The tools taken along: their numbers in the inventory and their models, 0 none.
    pub tools: [(i32, u32); 3],
    pub tasks: Option<List>,
}

/// A list of tasks, and what leads from it to others.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct List {
    pub tasks: Vec<Step>,
    pub dependencies: Vec<Dependency>,
}

/// A task.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// When it begins, in milliseconds from the burglary's begin (-1: at no time of its own).
    pub at: i32,
    /// Its kind ([`names::ACTIONS`]).
    pub action: i32,
    /// What is done when nothing else is; what may not be interrupted.
    pub default: bool,
    pub critical: bool,
    pub parameters: Vec<Parameter>,
}

/// Which place in the people's bags: the original's number for the person and the thing.
type Place = i32;

/// The parameters of tasks, of the kinds 1 to 16.
#[derive(Debug, Clone, PartialEq)]
pub enum Parameter {
    /// A surface to walk on (a node of the world).
    Surface(u32),
    Position([f32; 3]),
    Radius(f32),
    /// An object, as a node of the world.
    Object(u32),
    Flag(i32),
    ActionName(Vec<u8>),
    /// Something done: what, to which object, with which thing (nodes of the world).
    ActionCode(i32, u32, u32),
    Number(i32),
    Time(i32),
    InventoryItem(u32),
    CurrentActionCode,
    Sound(Vec<u8>),
    /// Something done when it was recorded: what, to which object (its number), with which of
    /// the people's tools.
    RecordedActionCode(i32, u32, Place),
    /// An object by its number.
    RecordedObject(u32),
    /// Where the camera is, what it looks at, and three numbers no task uses.
    Camera([f32; 3], [f32; 3], [f32; 3]),
    Text(Vec<u8>),
}

/// What makes an object leave its list of tasks for another one: the kinds that are set are
/// what is waited for.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Dependency {
    /// Something done to the object (or another one), with a thing: nodes of the world.
    pub code: (i32, u32, u32),
    /// The scripts' flags that count, and how they have to be.
    pub flags: u32,
    pub values: u32,
    /// From which chapter of the story on.
    pub story: i32,
    /// The thing done has no other effect.
    pub suppress: bool,
    /// The other list.
    pub list: List,
    /// The tasks (their places in this list) during which it counts, -1 for one that is gone.
    pub during: Vec<i32>,
    pub by_code: bool,
    pub by_timer: bool,
    pub by_states: bool,
    pub by_flags: bool,
    /// The list is a recorded plan.
    pub planned: bool,
    /// The timer: the time, how much earlier or later it may be, and whether it comes again.
    pub time: i32,
    pub tolerance: i32,
    pub again: bool,
    /// The states ([`names::STATES`]) and whether they have to be set.
    pub states: Vec<(i32, bool)>,
}

// --- The original's file --------------------------------------------------------------------------

impl In<'_> {
    fn parameter(&mut self) -> Result<Parameter, Error> {
        use Parameter as P;
        Ok(match self.word()? {
            1 => P::Surface(self.word()?),
            2 => P::Position(self.three()?),
            3 => P::Radius(self.float()?),
            4 => P::Object(self.word()?),
            5 => P::Flag(self.int()?),
            6 => P::ActionName(self.text()?),
            7 => {
                let (code, object, thing) = self.code()?;
                P::ActionCode(code, object, thing)
            }
            8 => P::Number(self.int()?),
            9 => P::Time(self.int()?),
            10 => P::InventoryItem(self.word()?),
            11 => P::CurrentActionCode,
            12 => P::Sound(self.text()?),
            13 => {
                let (code, object, place) = self.code()?;
                P::RecordedActionCode(code, object, place as i32)
            }
            14 => P::RecordedObject(self.word()?),
            15 => P::Camera(self.three()?, self.three()?, self.three()?),
            16 => P::Text(self.text()?),
            n => return Err(format!("{}: a parameter of the kind {n}", self.what)),
        })
    }

    fn code(&mut self) -> Result<(i32, u32, u32), Error> {
        let mut c = self.chunk(b"ACOD", "something done")?;
        c.is(0, "version")?;
        let code = (c.int()?, c.word()?, c.word()?);
        c.end()?;
        Ok(code)
    }

    fn step(&mut self) -> Result<Step, Error> {
        self.is(0, "version")?;
        let s = Step {
            at: self.int()?,
            action: self.int()?,
            default: self.yes()?,
            critical: self.yes()?,
            parameters: (0..self.count()?)
                .map(|_| self.parameter())
                .collect::<Result<_, _>>()?,
        };
        self.end()?;
        Ok(s)
    }

    fn dependency(&mut self) -> Result<Dependency, Error> {
        self.is(DEPENDENCY, "version")?;
        let d = Dependency {
            code: self.code()?,
            flags: self.word()?,
            values: self.word()?,
            story: self.int()?,
            suppress: self.yes()?,
            list: self.list()?,
            during: (0..self.count()?)
                .map(|_| self.int())
                .collect::<Result<_, _>>()?,
            by_code: self.yes()?,
            by_timer: self.yes()?,
            by_states: self.yes()?,
            by_flags: self.yes()?,
            planned: self.yes()?,
            time: self.int()?,
            tolerance: self.int()?,
            again: self.yes()?,
            states: (0..self.count()?)
                .map(|_| Ok((self.int()?, self.yes()?)))
                .collect::<Result<_, Error>>()?,
        };
        self.end()?;
        Ok(d)
    }

    /// The `TALI` chunk.
    fn list(&mut self) -> Result<List, Error> {
        let mut c = self.chunk(b"TALI", "a list of tasks")?;
        c.is(0, "version")?;
        let mut list = List::default();
        while c.next(b"TASK") {
            list.tasks.push(c.chunk(b"TASK", "a task")?.step()?);
        }
        while c.next(b"DPND") {
            let mut d = c.chunk(b"DPND", "a dependency")?;
            list.dependencies.push(d.dependency()?);
        }
        c.chunk(b"END ", "the end of a list")?.end()?;
        c.end()?;
        Ok(list)
    }

    fn next(&self, tag: &[u8; 4]) -> bool {
        self.data[self.at..].starts_with(tag)
    }
}

impl Out {
    fn code(&mut self, code: i32, object: u32, thing: u32) {
        self.chunk(b"ACOD", |o| {
            o.word(0);
            o.int(code);
            o.word(object);
            o.word(thing);
        });
    }

    fn parameter(&mut self, p: &Parameter) {
        use Parameter as P;
        self.word(p.kind());
        match p {
            P::Surface(n) | P::Object(n) | P::InventoryItem(n) | P::RecordedObject(n) => {
                self.word(*n);
            }
            P::Position(v) => self.floats(v),
            P::Radius(f) => self.floats(&[*f]),
            P::Flag(n) | P::Number(n) | P::Time(n) => self.int(*n),
            P::ActionName(t) | P::Sound(t) | P::Text(t) => self.text(t),
            P::ActionCode(code, object, thing) => self.code(*code, *object, *thing),
            P::RecordedActionCode(code, object, place) => self.code(*code, *object, *place as u32),
            P::CurrentActionCode => {}
            P::Camera(a, b, c) => [a, b, c].iter().for_each(|v| self.floats(*v)),
        }
    }

    fn list(&mut self, list: &List) {
        self.chunk(b"TALI", |o| {
            o.word(0);
            for s in &list.tasks {
                o.chunk(b"TASK", |o| {
                    o.word(0);
                    o.int(s.at);
                    o.int(s.action);
                    o.yes(&[s.default, s.critical]);
                    o.word(s.parameters.len() as u32);
                    s.parameters.iter().for_each(|p| o.parameter(p));
                });
            }
            for d in &list.dependencies {
                o.chunk(b"DPND", |o| {
                    o.word(DEPENDENCY);
                    o.code(d.code.0, d.code.1, d.code.2);
                    o.word(d.flags);
                    o.word(d.values);
                    o.int(d.story);
                    o.yes(&[d.suppress]);
                    o.list(&d.list);
                    o.word(d.during.len() as u32);
                    d.during.iter().for_each(|&n| o.int(n));
                    o.yes(&[d.by_code, d.by_timer, d.by_states, d.by_flags, d.planned]);
                    o.int(d.time);
                    o.int(d.tolerance);
                    o.yes(&[d.again]);
                    o.word(d.states.len() as u32);
                    for &(state, set) in &d.states {
                        o.int(state);
                        o.yes(&[set]);
                    }
                });
            }
            o.chunk(b"END ", |_| {});
        });
    }
}

impl Plan {
    /// The original's file.
    pub fn from_bytes(data: &[u8]) -> Result<Plan, Error> {
        let mut f = In {
            data,
            at: 0,
            what: "the plan",
        };
        f.chunk(b"BURG", "its begin")?.end()?;
        let (title, picture) = f.info()?;
        let mut c = f.chunk(b"HEAD", "the plan itself")?;
        c.is(HEAD, "version")?;
        let (burglary, length, car) = (c.int()?, c.int()?, c.word()?);
        let mut people = Vec::new();
        for _ in 0..c.count()? {
            people.push(Person {
                number: c.word()?,
                chosen: c.yes()?,
                share: c.float()?,
                tools: [
                    (c.int()?, c.word()?),
                    (c.int()?, c.word()?),
                    (c.int()?, c.word()?),
                ],
                tasks: if c.next(b"TALI") {
                    Some(c.list()?)
                } else {
                    None
                },
            });
        }
        c.end()?;
        f.chunk(b"EOF ", "its end")?.end()?;
        f.end()?;
        Ok(Plan {
            title,
            picture,
            burglary,
            length,
            car,
            people,
        })
    }

    /// As the original's file.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut f = Out::default();
        f.chunk(b"BURG", |_| {});
        f.info(&self.title, self.picture.as_deref());
        f.chunk(b"HEAD", |o| {
            o.word(HEAD);
            o.int(self.burglary);
            o.int(self.length);
            o.word(self.car);
            o.word(self.people.len() as u32);
            for p in &self.people {
                o.word(p.number);
                o.yes(&[p.chosen]);
                o.floats(&[p.share]);
                for (number, model) in p.tools {
                    o.int(number);
                    o.word(model);
                }
                if let Some(list) = &p.tasks {
                    o.list(list);
                }
            }
        });
        f.chunk(b"EOF ", |_| {});
        f.0
    }
}

// --- JSON -----------------------------------------------------------------------------------------

impl Parameter {
    const NAMES: [&str; 16] = [
        "surface",
        "position",
        "radius",
        "object_node",
        "flag",
        "action_name",
        "action_code",
        "number",
        "time",
        "inventory_item",
        "current_action_code",
        "sound",
        "recorded_action",
        "recorded_object",
        "camera",
        "text",
    ];

    /// The original's number for its kind.
    fn kind(&self) -> u32 {
        use Parameter as P;
        match self {
            P::Surface(_) => 1,
            P::Position(_) => 2,
            P::Radius(_) => 3,
            P::Object(_) => 4,
            P::Flag(_) => 5,
            P::ActionName(_) => 6,
            P::ActionCode(..) => 7,
            P::Number(_) => 8,
            P::Time(_) => 9,
            P::InventoryItem(_) => 10,
            P::CurrentActionCode => 11,
            P::Sound(_) => 12,
            P::RecordedActionCode(..) => 13,
            P::RecordedObject(_) => 14,
            P::Camera(..) => 15,
            P::Text(_) => 16,
        }
    }
}

/// What the parameters of the tasks that are recorded mean (for the reader only).
fn meanings(action: i32) -> &'static [&'static str] {
    match names::ACTIONS.get(action as usize) {
        Some(&"walk_to") => &["finish", "until", "to"],
        Some(&"walk_and_do") => &["finish", "until", "object", "what"],
        _ => &[],
    }
}

/// A place in the people's bags (`person << 8 | place`, with 0x40 set one of the loot) as the
/// original counts them.
fn place(n: Place) -> J {
    let (person, loot, at) = (n >> 8, n & 0x40 != 0, n & 0x3f);
    if n < 0 || n & 0x80 != 0 {
        return json::int(n);
    }
    J::Map(vec![
        ("person", json::int(person)),
        (if loot { "loot" } else { "tool" }, json::int(at)),
    ])
}

fn from_place(v: &Json) -> Option<Place> {
    let Some(m) = v.as_object() else {
        return json::whole(v);
    };
    let part = |name: &str| m.get(name).map(json::whole);
    let person = part("person")??;
    let (at, loot) = match part("loot") {
        Some(at) => (at?, 0x40),
        None => (part("tool")??, 0),
    };
    ((0..0x40).contains(&at) && (0..0x80_0000).contains(&person)).then_some(person << 8 | loot | at)
}

impl Writer<'_> {
    fn plan_parameter(&self, p: &Parameter, means: Option<&&str>) -> J {
        use Parameter as P;
        let coded = |code: i32, object: J, with: &'static str, thing: Option<J>| {
            let mut m = M::default();
            m.put("code", json::code(code));
            m.put("object", object);
            if let Some(thing) = thing {
                m.put(with, thing);
            }
            J::Map(m.0)
        };
        let value = match p {
            P::Surface(n) | P::Object(n) | P::InventoryItem(n) => json::int(*n),
            P::Position(v) => json::floats(v),
            P::Radius(f) => json::float(*f),
            P::Flag(n) | P::Number(n) => json::int(*n),
            P::Time(n) => json::clock(*n),
            P::ActionName(t) | P::Sound(t) | P::Text(t) => self.text(t),
            P::ActionCode(code, object, thing) => {
                let thing = (*thing != 0).then(|| json::int(*thing));
                coded(*code, json::int(*object), "item_node", thing)
            }
            P::CurrentActionCode => J::Plain("true".into()),
            P::RecordedActionCode(code, object, at) => {
                let with = (*at != -1).then(|| place(*at));
                coded(*code, self.who(*object), "with", with)
            }
            P::RecordedObject(n) => self.who(*n),
            P::Camera(a, b, c) => J::Map(vec![
                ("position", json::floats(a)),
                ("looks_at", json::floats(b)),
                ("unused", json::floats(c)),
            ]),
        };
        let mut m = M::default();
        m.put(Parameter::NAMES[p.kind() as usize - 1], value);
        if let Some(means) = means {
            m.put("means", json::string(means));
        }
        J::Map(m.0)
    }

    fn plan_tasks(&self, m: &mut M, list: &List) {
        let task = |s: &Step| {
            let mut m = M::default();
            m.put("at", json::clock(s.at));
            let name = usize::try_from(s.action).ok();
            let name = name.and_then(|n| names::ACTIONS.get(n));
            m.put(
                "action",
                match name {
                    Some(n) if !n.is_empty() => json::string(n),
                    _ => json::int(s.action),
                },
            );
            m.yes("default", s.default);
            m.yes("critical", s.critical);
            let means = meanings(s.action);
            let all = s.parameters.iter().enumerate();
            let all = all.map(|(i, p)| self.plan_parameter(p, means.get(i)));
            m.list("parameters", all.collect());
            J::Map(m.0)
        };
        m.put("tasks", J::List(list.tasks.iter().map(task).collect()));
        let dependency = |d: &Dependency| {
            let mut m = M::default();
            m.yes("by_code", d.by_code);
            m.yes("by_timer", d.by_timer);
            m.yes("by_states", d.by_states);
            m.yes("by_flags", d.by_flags);
            m.yes("planned", d.planned);
            m.put("code", json::code(d.code.0));
            if (d.code.1, d.code.2) != (0, 0) {
                m.put("object_node", json::int(d.code.1));
                m.put("item_node", json::int(d.code.2));
            }
            for (name, bits) in [("flags", d.flags), ("flags_set", d.values)] {
                let bits = (0..32).filter(|b| bits >> b & 1 == 1);
                m.list(name, bits.map(|b: i32| json::int(b + 1)).collect());
            }
            m.int("story", d.story, 0);
            m.yes("suppress_code", d.suppress);
            let during = d.during.iter().map(|&n| json::int(n));
            m.list("during_tasks", during.collect());
            if d.time != 0 {
                m.put("time", json::clock(d.time));
            }
            m.int("tolerance_ms", d.tolerance, 0);
            m.yes("again", d.again);
            let state = |&(n, set): &(i32, bool)| {
                let name = usize::try_from(n).ok().and_then(|n| names::STATES.get(n));
                let name = name.map_or_else(|| json::int(n), |s| json::string(s));
                J::Map(vec![("state", name), ("set", J::Plain(set.to_string()))])
            };
            m.list("states", d.states.iter().map(state).collect());
            self.plan_tasks(&mut m, &d.list);
            J::Map(m.0)
        };
        let all = list.dependencies.iter().map(dependency);
        m.list("dependencies", all.collect());
    }

    fn plan_person(&self, p: &Person) -> J {
        let mut m = M::default();
        m.put("number", json::int(p.number));
        if let Some(name) = (self.name)(p.number) {
            m.put("name", json::string(&name));
        }
        m.yes("chosen", p.chosen);
        m.put("share", json::float(p.share));
        let used = p.tools.iter().rposition(|t| *t != (0, 0));
        let tools = p.tools[..used.map_or(0, |n| n + 1)].iter();
        let tools = tools.map(|&(number, model)| {
            J::Map(vec![
                ("number", json::int(number)),
                ("model", json::int(model)),
            ])
        });
        m.list("tools", tools.collect());
        if let Some(list) = &p.tasks {
            self.plan_tasks(&mut m, list);
        }
        J::Map(m.0)
    }
}

/// The plan as JSON, as [`json::export`] a saved game.
pub fn export(p: &Plan, code_page: u16, name: &dyn Fn(u32) -> Option<String>) -> String {
    let w = Writer { code_page, name };
    let mut m = w.head(FORMAT, &p.title, p.picture.as_deref());
    let burglary = usize::try_from(p.burglary).ok();
    let burglary = burglary.and_then(|n| names::BURGLARY.get(n.checked_sub(1)?));
    m.put(
        "burglary",
        burglary.map_or_else(|| json::int(p.burglary), |n| json::string(n)),
    );
    m.put("length", json::clock(p.length));
    m.put("car", json::int(p.car));
    m.put(
        "people",
        J::List(p.people.iter().map(|p| w.plan_person(p)).collect()),
    );
    let mut out = String::new();
    J::Map(m.0).open(5, 0, &mut out);
    out.push('\n');
    out
}

fn vector(v: &Json) -> Option<[f32; 3]> {
    let l: Option<Vec<f32>> = v.as_array()?.iter().map(json::real).collect();
    l?.try_into().ok()
}

impl Reader {
    fn plan_parameter(&mut self, at: String, v: &Json) -> Result<Parameter, Error> {
        use Parameter as P;
        let mut d = Doc::new(v, at)?;
        d.get("means");
        let mut given = Parameter::NAMES.iter().filter(|n| v.get(**n).is_some());
        let (Some(&name), None) = (given.next(), given.next()) else {
            return Err(format!("{}: one value of a known kind wanted", d.path));
        };
        let here = d.at(name);
        let v = d.get(name).unwrap_or(&Json::Null);
        let wrong = || json::wrong(&here, "another kind of value", v);
        let number = || json::number(v).ok_or_else(wrong);
        let whole = || json::whole(v).ok_or_else(wrong);
        let text = |r: &Reader| r.encode(here.clone(), v.as_str().ok_or_else(wrong)?);
        let p = match name {
            "surface" => P::Surface(number()?),
            "position" => P::Position(vector(v).ok_or_else(wrong)?),
            "radius" => P::Radius(json::real(v).ok_or_else(wrong)?),
            "object_node" => P::Object(number()?),
            "flag" => P::Flag(whole()?),
            "action_name" => P::ActionName(text(self)?),
            "number" => P::Number(whole()?),
            "time" => P::Time(json::time(v).ok_or_else(wrong)?),
            "inventory_item" => P::InventoryItem(number()?),
            "current_action_code" => P::CurrentActionCode,
            "sound" => P::Sound(text(self)?),
            "recorded_object" => P::RecordedObject(json::who(v).ok_or_else(wrong)?),
            "text" => P::Text(text(self)?),
            "action_code" | "recorded_action" => {
                let mut c = Doc::new(v, here.clone())?;
                let code = c.value("code", 0, "what was done", json::from_code)?;
                let object = c.who("object")?;
                let p = if name == "action_code" {
                    P::ActionCode(code, object, c.word("item_node")?)
                } else {
                    let with = c.value("with", -1, "somebody's tool", from_place)?;
                    P::RecordedActionCode(code, object, with)
                };
                c.done(self);
                p
            }
            _ => {
                let mut c = Doc::new(v, here.clone())?;
                let p = P::Camera(
                    c.three("position")?,
                    c.three("looks_at")?,
                    c.three("unused")?,
                );
                c.done(self);
                p
            }
        };
        d.done(self);
        Ok(p)
    }

    fn plan_tasks(&mut self, d: &mut Doc<'_>) -> Result<List, Error> {
        let mut list = List::default();
        for (at, v) in d.list("tasks")? {
            let mut t = Doc::new(v, at)?;
            let action = t.value("action", 54, "a kind of task", |v| match v.as_str() {
                Some("") => None,
                Some(s) => Some(names::ACTIONS.iter().position(|&n| n == s)? as i32),
                None => json::whole(v),
            })?;
            let mut parameters = Vec::new();
            for (at, v) in t.list("parameters")? {
                parameters.push(self.plan_parameter(at, v)?);
            }
            list.tasks.push(Step {
                at: t.clock("at")?,
                action,
                default: t.yes("default")?,
                critical: t.yes("critical")?,
                parameters,
            });
            t.done(self);
        }
        for (at, v) in d.list("dependencies")? {
            let mut p = Doc::new(v, at)?;
            let flags = p.bits("flags")?;
            let values = p.bits("flags_set")?;
            let mut during = Vec::new();
            for (at, v) in p.list("during_tasks")? {
                during.push(json::whole(v).ok_or_else(|| json::wrong(&at, "a place", v))?);
            }
            let mut states = Vec::new();
            for (at, v) in p.list("states")? {
                let mut s = Doc::new(v, at)?;
                let state = s.value("state", 0, "a state", |v| match v.as_str() {
                    Some(s) => Some(names::STATES.iter().position(|&n| n == s)? as i32),
                    None => json::whole(v),
                })?;
                states.push((state, s.yes("set")?));
                s.done(self);
            }
            list.dependencies.push(Dependency {
                code: (
                    p.value("code", 0, "what was done", json::from_code)?,
                    p.word("object_node")?,
                    p.word("item_node")?,
                ),
                flags,
                values,
                story: p.int("story", 0)?,
                suppress: p.yes("suppress_code")?,
                list: self.plan_tasks(&mut p)?,
                during,
                by_code: p.yes("by_code")?,
                by_timer: p.yes("by_timer")?,
                by_states: p.yes("by_states")?,
                by_flags: p.yes("by_flags")?,
                planned: p.yes("planned")?,
                time: p.clock("time")?,
                tolerance: p.int("tolerance_ms", 0)?,
                again: p.yes("again")?,
                states,
            });
            p.done(self);
        }
        Ok(list)
    }
}

/// A plan from its JSON, and the names in it that mean nothing.
pub fn import(text: &str) -> Result<(Plan, Vec<String>), Error> {
    let v: Json = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let mut d = Doc::new(&v, String::new())?;
    let (mut r, title, picture) = Reader::head(&mut d, FORMAT)?;
    let burglary = d.value("burglary", None, "a burglary's name", |v| {
        Some(Some(match v.as_str() {
            Some(s) => names::BURGLARY.iter().position(|&n| n == s)? as i32 + 1,
            None => json::whole(v)?,
        }))
    })?;
    let burglary = burglary.ok_or(format!("no burglary (1 to {BURGLARIES}, or its name)"))?;
    let mut people = Vec::new();
    for (at, v) in d.list("people")? {
        let mut p = Doc::new(v, at)?;
        p.get("name");
        let mut tools = [(0, 0); 3];
        let given = p.list("tools")?;
        if given.len() > tools.len() {
            return Err(format!("{}: more than three tools", p.path));
        }
        for (tool, (at, v)) in tools.iter_mut().zip(given) {
            let mut t = Doc::new(v, at)?;
            *tool = (t.int("number", 0)?, t.word("model")?);
            t.done(&mut r);
        }
        people.push(Person {
            number: p.word("number")?,
            chosen: p.yes("chosen")?,
            share: p.float("share", 0.0)?,
            tools,
            tasks: match v.get("tasks") {
                Some(_) => Some(r.plan_tasks(&mut p)?),
                None => None,
            },
        });
        p.done(&mut r);
    }
    let plan = Plan {
        title,
        picture,
        burglary,
        length: d.clock("length")?,
        car: d.word("car")?,
        people,
    };
    d.done(&mut r);
    Ok((plan, r.unknown))
}
