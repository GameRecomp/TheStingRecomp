// SPDX-License-Identifier: MIT
//! A saved game as JSON, every value under a readable name, and back. The picture is a PNG in
//! base64.
//!
//! What has its usual value is left out (no, 0, no text, a task list at its begin), so a file may
//! be as short as one likes; where the usual value is another, [`Doc`]'s readers say so. The names of
//! objects come from the running game and are for the reader only: the number counts.

use crate::{
    charset, names, picture, title_parts, Abilities, Camera, Condition, Dialog, Error, Game, Item,
    Kind, Object, Options, Save, Task, Tool, CAR,
};
use serde_json::{Map, Value as Json};

pub const FORMAT: &str = "thesting-save";
pub const VERSION: i64 = 1;

// --- Writing --------------------------------------------------------------------------------------

/// JSON about to be written, its names in the order they were given.
pub(crate) enum J {
    Plain(String),
    List(Vec<J>),
    Map(Vec<(&'static str, J)>),
}

impl J {
    /// On one line.
    pub(crate) fn flat(&self, out: &mut String) {
        let mut sep = "";
        match self {
            J::Plain(s) => out.push_str(s),
            J::List(l) => {
                out.push('[');
                for v in l {
                    out.push_str(sep);
                    v.flat(out);
                    sep = ", ";
                }
                out.push(']');
            }
            J::Map(m) => {
                out.push('{');
                for (k, v) in m {
                    out.push_str(sep);
                    out.push_str(&format!("\"{k}\": "));
                    v.flat(out);
                    sep = ", ";
                }
                out.push('}');
            }
        }
    }

    /// Opened for `levels` more levels, then on one line.
    pub(crate) fn open(&self, levels: usize, indent: usize, out: &mut String) {
        let line = |out: &mut String, n: usize, first: bool| {
            out.push_str(if first { "\n" } else { ",\n" });
            out.push_str(&"  ".repeat(n));
        };
        let close = |out: &mut String, with: char| {
            out.push('\n');
            out.push_str(&"  ".repeat(indent));
            out.push(with);
        };
        match self {
            J::Map(m) if levels > 0 && !m.is_empty() => {
                out.push('{');
                for (i, (k, v)) in m.iter().enumerate() {
                    line(out, indent + 1, i == 0);
                    out.push_str(&format!("\"{k}\": "));
                    v.open(levels - 1, indent + 1, out);
                }
                close(out, '}');
            }
            // A list of plain numbers or names stays on its line.
            J::List(l) if levels > 0 && l.iter().any(|v| !matches!(v, J::Plain(_))) => {
                out.push('[');
                for (i, v) in l.iter().enumerate() {
                    line(out, indent + 1, i == 0);
                    v.open(levels - 1, indent + 1, out);
                }
                close(out, ']');
            }
            _ => self.flat(out),
        }
    }
}

pub(crate) fn string(s: &str) -> J {
    J::Plain(Json::from(s).to_string())
}

pub(crate) fn int(n: impl Into<i64>) -> J {
    J::Plain(n.into().to_string())
}

/// As short as it can be and still be this number; what is no number as its bits.
pub(crate) fn float(f: f32) -> J {
    if f.is_finite() {
        let s = format!("{f:?}");
        J::Plain(s)
    } else {
        string(&format!("{:#010x}", f.to_bits()))
    }
}

pub(crate) fn floats(f: &[f32]) -> J {
    J::List(f.iter().map(|&f| float(f)).collect())
}

/// What is written of a map: only what is not as usual.
#[derive(Default)]
pub(crate) struct M(pub(crate) Vec<(&'static str, J)>);

impl M {
    pub(crate) fn put(&mut self, name: &'static str, v: J) {
        self.0.push((name, v));
    }
    pub(crate) fn yes(&mut self, name: &'static str, b: bool) {
        if b {
            self.put(name, J::Plain("true".into()));
        }
    }
    pub(crate) fn int(&mut self, name: &'static str, n: i32, usual: i32) {
        if n != usual {
            self.put(name, int(n));
        }
    }
    pub(crate) fn float(&mut self, name: &'static str, f: f32, usual: f32) {
        if f.to_bits() != usual.to_bits() {
            self.put(name, float(f));
        }
    }
    pub(crate) fn list(&mut self, name: &'static str, l: Vec<J>) {
        if !l.is_empty() {
            self.put(name, J::List(l));
        }
    }
}

/// Writes one saved game.
pub(crate) struct Writer<'a> {
    pub(crate) code_page: u16,
    pub(crate) name: &'a dyn Fn(u32) -> Option<String>,
}

impl Writer<'_> {
    /// What a file begins with: its form, its name, the picture.
    pub(crate) fn head(&self, format: &str, title: &[u8], picture: Option<&[u8]>) -> M {
        let mut m = M::default();
        m.put("format", string(format));
        m.put("version", int(VERSION));
        m.put("code_page", int(self.code_page));
        let (name, at) = title_parts(title);
        let at = at.map(|t| charset::decode(t, self.code_page));
        match at.and_then(|t| names::saved_at(&t)) {
            Some(at) => {
                m.put("name", self.text(name));
                m.put("saved_at", string(&at));
            }
            None => m.put("title", self.text(title)),
        }
        if let Some(p) = picture {
            m.put(
                "picture",
                J::Map(vec![
                    ("width", int(picture::SIDE as i64)),
                    ("height", int(picture::SIDE as i64)),
                    ("png_base64", string(&picture::base64(&picture::to_png(p)))),
                ]),
            );
        }
        m
    }

    pub(crate) fn text(&self, t: &[u8]) -> J {
        string(&charset::decode(t, self.code_page))
    }

    pub(crate) fn put_text(&self, m: &mut M, name: &'static str, t: &[u8]) {
        if !t.is_empty() {
            m.put(name, self.text(t));
        }
    }

    /// A list of dialogs (`2 , 3 , 4`): its numbers, or the text if it is written otherwise.
    pub(crate) fn numbers(&self, m: &mut M, name: &'static str, t: &[u8]) {
        if t.is_empty() {
            return;
        }
        let text = charset::decode(t, self.code_page);
        let list: Option<Vec<i32>> = text.split(" , ").map(|n| n.parse().ok()).collect();
        let list = list.filter(|l| joined(l) == text);
        m.put(
            name,
            match list {
                Some(l) => J::List(l.into_iter().map(int).collect()),
                None => string(&text),
            },
        );
    }

    /// An object: the getaway car, or its number, with its name if it is known.
    pub(crate) fn who(&self, number: u32) -> J {
        if number == CAR {
            return string("getaway_car");
        }
        match (self.name)(number) {
            Some(name) => J::Map(vec![("number", int(number)), ("name", string(&name))]),
            None => int(number),
        }
    }

    pub(crate) fn dialogs(&self, m: &mut M, all: &[Dialog]) {
        let one = |(i, d): (usize, &Dialog)| {
            let mut m = M::default();
            m.put("number", int(i as i64 + 1));
            m.yes("active", d.active);
            m.yes("always", d.always);
            self.put_text(&mut m, "question", &d.question);
            self.put_text(&mut m, "answer", &d.answer);
            self.numbers(&mut m, "switches_on", &d.on);
            self.numbers(&mut m, "switches_off", &d.off);
            self.numbers(&mut m, "makes_lasting", &d.always_on);
            self.numbers(&mut m, "makes_passing", &d.always_off);
            m.int("story", d.story, 0);
            m.int("coolness", d.coolness, 0);
            m.int("event", d.event, 0);
            J::Map(m.0)
        };
        m.list("dialogs", all.iter().enumerate().map(one).collect());
    }

    pub(crate) fn condition(&self, m: &mut M, c: &Condition) {
        match c {
            Condition::Nothing(_) => {}
            Condition::Tool(left) => m.put("condition", float(*left)),
            Condition::Immobile {
                open,
                active,
                locked,
            } => {
                m.yes("open", *open);
                m.yes("switched_on", *active);
                m.yes("locked", *locked);
            }
            Condition::Opening { open, locked, .. } => {
                m.yes("open", *open);
                m.yes("locked", *locked);
            }
            Condition::Other(_, dialogs) => self.dialogs(m, dialogs),
            Condition::Character(dialogs, a) => {
                let mut b = M::default();
                b.int("age", a.age, 0);
                for (name, f) in [
                    ("skillfulness", a.skillfulness),
                    ("alarm_systems", a.alarm_systems),
                    ("weight", a.weight),
                    ("pick_locks", a.pick_locks),
                    ("pick_safes", a.pick_safes),
                    ("fighting", a.fighting),
                    ("strength", a.strength),
                    ("crime_records", a.crime_records),
                    ("coolness", a.coolness),
                ] {
                    b.float(name, f, 0.0);
                }
                if !b.0.is_empty() {
                    m.put("abilities", J::Map(b.0));
                }
                self.dialogs(m, dialogs);
            }
        }
    }

    pub(crate) fn time(&self, m: &mut M, name: &'static str, ms: i32) {
        if ms != 0 {
            m.put(name, clock(ms));
        }
    }

    pub(crate) fn task(&self, t: &Task) -> M {
        let mut m = M::default();
        self.time(&mut m, "since", t.since);
        m.int("current", t.current, 0);
        m.int("default", t.default, -1);
        if t.action != -1 {
            m.put("action", code(t.action));
        }
        for (name, n) in [("target", t.target), ("actor", t.actor)] {
            if n != 0 {
                m.put(name, self.who(n));
            }
        }
        if t.item != (0, 0) {
            m.put("item", int(t.item.0));
            m.put("item_model", int(t.item.1));
        }
        m
    }

    pub(crate) fn object(&self, o: &Object) -> J {
        let mut m = M::default();
        m.put("number", int(o.number));
        if let Some(name) = (self.name)(o.number) {
            m.put("name", string(&name));
        }
        m.put("type", string(o.condition.kind().name()));
        m.put("position", floats(&o.position));
        m.float("heading", o.heading, 0.0);
        m.yes("hidden", o.hidden);
        m.yes("later", o.later);
        m.yes("gone", o.gone);
        m.yes("processed", o.active);
        let flags = (0..32).filter(|b| o.flags >> b & 1 == 1);
        m.list("flags", flags.map(|b: i32| int(b + 1)).collect());
        self.condition(&mut m, &o.condition);
        let task = self.task(&o.task).0;
        if !task.is_empty() {
            m.put("task", J::Map(task));
        }
        let left = o.left.iter().map(|(t, exit)| {
            let mut m = self.task(t);
            m.put("left_by", int(*exit));
            J::Map(m.0)
        });
        m.list("tasks_left", left.collect());
        J::Map(m.0)
    }

    pub(crate) fn item(&self, i: &Item) -> J {
        let mut m = M::default();
        m.put("number", int(i.number));
        m.put("model", int(i.model));
        m.put("type", string(i.condition.kind().name()));
        let o = &i.options;
        self.put_text(&mut m, "name", &o.name);
        m.int("story", o.story, 0);
        m.yes("clickable", o.clickable);
        m.yes("process_when_visible", o.process_when_visible);
        m.yes("process_always", o.process_always);
        m.float("weight", o.weight, 0.0);
        m.float("value", o.value, 0.0);
        if let Some(t) = &o.tool {
            m.float("alarm_systems", t.alarm_systems, 0.0);
            m.float("pick_locks", t.pick_locks, 0.0);
            m.float("pick_safes", t.pick_safes, 0.0);
            m.float("strength", t.strength, 0.0);
            m.float("volume", t.volume, 0.0);
            m.yes("damaging", t.damaging);
            for (name, all) in [("works_on", &t.applicability), ("noise_on", &t.noise)] {
                let mut on = M::default();
                for (material, &f) in names::MATERIALS.iter().zip(all) {
                    on.float(material, f, 0.0);
                }
                if !on.0.is_empty() {
                    m.put(name, J::Map(on.0));
                }
            }
        }
        self.condition(&mut m, &i.condition);
        m.float("share", i.share, 1.0);
        // (The last ones without anybody need not be told of.)
        let used = |s: &(f32, u32)| s.0.to_bits() != 0 || s.1 != 0;
        let n = i.shares.iter().rposition(used).map_or(0, |n| n + 1);
        let shares = i.shares[..n].iter().map(|&(share, who)| {
            let mut m = M::default();
            if who != 0 {
                m.put("accomplice", self.who(who));
            }
            m.float("share", share, 0.0);
            J::Map(m.0)
        });
        m.list("accomplices_shares", shares.collect());
        J::Map(m.0)
    }

    pub(crate) fn game(&self, g: &Game) -> J {
        let mut m = M::default();
        m.put("clock", clock(g.clock));
        m.put("money", int(g.money));
        m.put("level", int(g.level));
        let done = g.burglaries.iter().zip(names::BURGLARY).filter(|b| *b.0);
        m.put(
            "burglaries_done",
            J::List(done.map(|b| string(b.1)).collect()),
        );
        let who = |l: &[u32]| J::List(l.iter().map(|&n| self.who(n)).collect());
        m.put("accomplices", who(&g.accomplices));
        m.put("cars", J::List(g.cars.iter().map(|&n| int(n)).collect()));
        m.put("next_item_number", int(g.next_item));
        m.put(
            "inventory",
            J::List(g.inventory.iter().map(|i| self.item(i)).collect()),
        );
        J::Map(m.0)
    }
}

fn joined(l: &[i32]) -> String {
    let l: Vec<String> = l.iter().map(i32::to_string).collect();
    l.join(" , ")
}

/// What was done to an object, by its name.
pub(crate) fn code(n: i32) -> J {
    let name = usize::try_from(n).ok().and_then(|n| names::CODES.get(n));
    name.map_or_else(|| int(n), |s| string(s))
}

pub(crate) fn from_code(v: &Json) -> Option<i32> {
    match v.as_str() {
        Some(s) => Some(names::CODES.iter().position(|&n| n == s)? as i32),
        None => whole(v),
    }
}

pub(crate) fn clock(ms: i32) -> J {
    names::clock(ms).map_or_else(|| int(ms), |s| string(&s))
}

/// The saved game as JSON. `code_page`: its texts'; `name`: what an object is called, if it is
/// known.
pub fn export(s: &Save, code_page: u16, name: &dyn Fn(u32) -> Option<String>) -> String {
    let w = Writer { code_page, name };
    let mut m = w.head(FORMAT, &s.title, s.picture.as_deref());
    m.put("game", w.game(&s.game));
    let c = &s.camera;
    m.put(
        "camera",
        J::Map(vec![
            ("position", floats(&c.position)),
            ("looks_at", floats(&c.looks_at)),
            ("direction", floats(&c.direction)),
            ("offset", floats(&c.offset)),
            ("zoom", float(c.zoom)),
        ]),
    );
    m.put(
        "objects",
        J::List(s.objects.iter().map(|o| w.object(o)).collect()),
    );
    let mut out = String::with_capacity(0x10_0000);
    J::Map(m.0).open(3, 0, &mut out);
    out.push('\n');
    out
}

// --- Reading --------------------------------------------------------------------------------------

/// A map of the file, where it is in it, and which of its names were asked for.
pub(crate) struct Doc<'a> {
    map: &'a Map<String, Json>,
    pub(crate) path: String,
    asked: Vec<&'static str>,
}

/// What is the same in the whole file.
pub(crate) struct Reader {
    code_page: u16,
    /// Names that mean nothing.
    pub(crate) unknown: Vec<String>,
}

pub(crate) fn wrong(path: &str, what: &str, v: &Json) -> Error {
    let mut v = v.to_string();
    if v.chars().count() > 60 {
        v = v.chars().take(60).chain("…".chars()).collect();
    }
    format!("{path}: {what} wanted, not {v}")
}

impl<'a> Doc<'a> {
    pub(crate) fn new(v: &'a Json, path: String) -> Result<Doc<'a>, Error> {
        let map = v.as_object().ok_or_else(|| wrong(&path, "{…}", v))?;
        Ok(Doc {
            map,
            path,
            asked: Vec::new(),
        })
    }
    pub(crate) fn at(&self, name: &str) -> String {
        if self.path.is_empty() {
            name.into()
        } else {
            format!("{}.{name}", self.path)
        }
    }
    pub(crate) fn get(&mut self, name: &'static str) -> Option<&'a Json> {
        self.asked.push(name);
        self.map.get(name).filter(|v| !v.is_null())
    }
    /// The value `name` as `read` takes it, `usual` if it is left out.
    pub(crate) fn value<T>(
        &mut self,
        name: &'static str,
        usual: T,
        what: &str,
        read: impl FnOnce(&'a Json) -> Option<T>,
    ) -> Result<T, Error> {
        match self.get(name) {
            None => Ok(usual),
            Some(v) => read(v).ok_or_else(|| wrong(&self.at(name), what, v)),
        }
    }
    pub(crate) fn yes(&mut self, name: &'static str) -> Result<bool, Error> {
        self.value(name, false, "true or false", Json::as_bool)
    }
    pub(crate) fn int(&mut self, name: &'static str, usual: i32) -> Result<i32, Error> {
        self.value(name, usual, "a whole number", whole)
    }
    pub(crate) fn word(&mut self, name: &'static str) -> Result<u32, Error> {
        self.value(name, 0, "a number from 0 on", number)
    }
    pub(crate) fn float(&mut self, name: &'static str, usual: f32) -> Result<f32, Error> {
        self.value(name, usual, "a number", real)
    }
    pub(crate) fn three(&mut self, name: &'static str) -> Result<[f32; 3], Error> {
        self.value(name, [0.0; 3], "three numbers", |v| {
            let l = v.as_array()?;
            let l: Option<Vec<f32>> = l.iter().map(real).collect();
            l?.try_into().ok()
        })
    }
    pub(crate) fn clock(&mut self, name: &'static str) -> Result<i32, Error> {
        self.value(name, 0, "a time like 17:49:25.120", time)
    }
    /// A list of flags by their numbers, from 1 on.
    pub(crate) fn bits(&mut self, name: &'static str) -> Result<u32, Error> {
        let mut bits = 0;
        for (at, v) in self.list(name)? {
            let n = number(v).filter(|n| (1..=32).contains(n));
            bits |= 1 << (n.ok_or_else(|| wrong(&at, "a flag from 1 to 32", v))? - 1);
        }
        Ok(bits)
    }
    pub(crate) fn who(&mut self, name: &'static str) -> Result<u32, Error> {
        self.value(name, 0, "an object's number", who)
    }
    pub(crate) fn list(&mut self, name: &'static str) -> Result<Vec<(String, &'a Json)>, Error> {
        let at = self.at(name);
        let l = self.value(name, None, "[…]", |v| v.as_array().map(Some))?;
        let l = l.into_iter().flatten().enumerate();
        Ok(l.map(|(i, v)| (format!("{at}[{i}]"), v)).collect())
    }
    pub(crate) fn map(&mut self, name: &'static str) -> Result<Option<Doc<'a>>, Error> {
        let at = self.at(name);
        self.get(name).map(|v| Doc::new(v, at)).transpose()
    }
    /// All of it is read.
    pub(crate) fn done(self, r: &mut Reader) {
        for name in self.map.keys() {
            if !self.asked.contains(&name.as_str()) {
                r.unknown.push(self.at(name));
            }
        }
    }
}

pub(crate) fn whole(v: &Json) -> Option<i32> {
    v.as_i64()?.try_into().ok()
}

/// A time of day, or milliseconds.
pub(crate) fn time(v: &Json) -> Option<i32> {
    v.as_str().map_or_else(|| whole(v), names::from_clock)
}

pub(crate) fn number(v: &Json) -> Option<u32> {
    v.as_u64()?.try_into().ok()
}

pub(crate) fn real(v: &Json) -> Option<f32> {
    if let Some(bits) = v.as_str().and_then(|s| s.strip_prefix("0x")) {
        return u32::from_str_radix(bits, 16).ok().map(f32::from_bits);
    }
    let f = v.as_f64()? as f32;
    f.is_finite().then_some(f)
}

pub(crate) fn who(v: &Json) -> Option<u32> {
    match v {
        // (The first version of this form took it for the player.)
        Json::String(s) if s == "getaway_car" || s == "player" => Some(CAR),
        Json::Object(m) => number(m.get("number")?),
        _ => number(v),
    }
}

impl Reader {
    /// What a file begins with ([`Writer::head`]): its name and picture.
    #[allow(clippy::type_complexity)]
    pub(crate) fn head(
        d: &mut Doc<'_>,
        format: &str,
    ) -> Result<(Reader, Vec<u8>, Option<Vec<u8>>), Error> {
        if d.get("format").and_then(Json::as_str) != Some(format) {
            return Err(format!("not of The Sting! (format: {format:?})"));
        }
        match d.get("version").and_then(Json::as_i64) {
            Some(VERSION) => {}
            n => return Err(format!("version {n:?} of the form, not {VERSION}")),
        }
        let code_page = d.int("code_page", 1252)?;
        let mut r = Reader {
            code_page: u16::try_from(code_page)
                .ok()
                .filter(|p| matches!(p, 1250..=1252))
                .ok_or("code_page: 1250, 1251 or 1252 wanted")?,
            unknown: Vec::new(),
        };
        let mut title = r.text(d, "title")?;
        let name = r.text(d, "name")?;
        let at = d.value("saved_at", None, "a time like 2026-11-29 06:18", |v| {
            names::from_saved_at(v.as_str()?).map(Some)
        })?;
        if title.is_empty() {
            title = name;
            if let Some(at) = at {
                title.push(b'\n');
                title.extend(at.into_bytes());
            }
        }
        let mut picture = None;
        if let Some(mut p) = d.map("picture")? {
            // Its size is the PNG's.
            p.get("width");
            p.get("height");
            let png = p.value("png_base64", "", "a PNG in base64", Json::as_str)?;
            let png = picture::from_base64(png).and_then(|b| picture::from_png(&b));
            picture = Some(png.map_err(|e| format!("picture: {e}"))?);
            p.done(&mut r);
        }
        Ok((r, title, picture))
    }

    pub(crate) fn encode(&self, at: String, s: &str) -> Result<Vec<u8>, Error> {
        charset::encode(s, self.code_page).ok_or_else(|| {
            format!(
                "{at}: {s:?} has letters that code page {} does not",
                self.code_page
            )
        })
    }

    pub(crate) fn text(&self, d: &mut Doc<'_>, name: &'static str) -> Result<Vec<u8>, Error> {
        let s = d.value(name, "", "a text", Json::as_str)?;
        self.encode(d.at(name), s)
    }

    /// The numbers of dialogs, as the game's text.
    pub(crate) fn numbers(&self, d: &mut Doc<'_>, name: &'static str) -> Result<Vec<u8>, Error> {
        let s = d.value(name, String::new(), "a list of numbers", |v| match v {
            Json::String(s) => Some(s.clone()),
            _ => {
                let l: Option<Vec<i32>> = v.as_array()?.iter().map(whole).collect();
                Some(joined(&l?))
            }
        })?;
        self.encode(d.at(name), &s)
    }

    pub(crate) fn dialogs(&mut self, d: &mut Doc<'_>) -> Result<Vec<Dialog>, Error> {
        let mut out = Vec::new();
        for (at, v) in d.list("dialogs")? {
            let mut d = Doc::new(v, at)?;
            // Their places in the list are their numbers.
            let n = d.int("number", out.len() as i32 + 1)?;
            if n != out.len() as i32 + 1 {
                return Err(format!("{}: number {n} at place {}", d.path, out.len() + 1));
            }
            out.push(Dialog {
                active: d.yes("active")?,
                always: d.yes("always")?,
                question: self.text(&mut d, "question")?,
                answer: self.text(&mut d, "answer")?,
                on: self.numbers(&mut d, "switches_on")?,
                off: self.numbers(&mut d, "switches_off")?,
                always_on: self.numbers(&mut d, "makes_lasting")?,
                always_off: self.numbers(&mut d, "makes_passing")?,
                story: d.int("story", 0)?,
                coolness: d.int("coolness", 0)?,
                event: d.int("event", 0)?,
            });
            d.done(self);
        }
        Ok(out)
    }

    pub(crate) fn kind(d: &mut Doc<'_>) -> Result<Kind, Error> {
        let kind = d.value("type", None, "a type of object", |v| {
            Kind::from_name(v.as_str()?).map(Some)
        })?;
        kind.ok_or_else(|| format!("{}: has no type", d.path))
    }

    pub(crate) fn condition(&mut self, d: &mut Doc<'_>, kind: Kind) -> Result<Condition, Error> {
        Ok(match kind {
            Kind::Item | Kind::Loot | Kind::Car => Condition::Nothing(kind),
            Kind::Tool => Condition::Tool(d.float("condition", 0.0)?),
            Kind::Immobile => Condition::Immobile {
                open: d.yes("open")?,
                active: d.yes("switched_on")?,
                locked: d.yes("locked")?,
            },
            Kind::Door | Kind::Window => Condition::Opening {
                kind,
                open: d.yes("open")?,
                locked: d.yes("locked")?,
            },
            Kind::CharacterB | Kind::CharacterC => Condition::Other(kind, self.dialogs(d)?),
            Kind::CharacterA => {
                let mut a = Abilities::default();
                if let Some(mut d) = d.map("abilities")? {
                    a = Abilities {
                        age: d.int("age", 0)?,
                        skillfulness: d.float("skillfulness", 0.0)?,
                        alarm_systems: d.float("alarm_systems", 0.0)?,
                        weight: d.float("weight", 0.0)?,
                        pick_locks: d.float("pick_locks", 0.0)?,
                        pick_safes: d.float("pick_safes", 0.0)?,
                        fighting: d.float("fighting", 0.0)?,
                        strength: d.float("strength", 0.0)?,
                        crime_records: d.float("crime_records", 0.0)?,
                        coolness: d.float("coolness", 0.0)?,
                    };
                    d.done(self);
                }
                Condition::Character(self.dialogs(d)?, a)
            }
        })
    }

    pub(crate) fn task(d: &mut Doc<'_>) -> Result<Task, Error> {
        Ok(Task {
            since: d.clock("since")?,
            current: d.int("current", 0)?,
            default: d.int("default", -1)?,
            action: d.value("action", -1, "what was done", from_code)?,
            target: d.who("target")?,
            actor: d.who("actor")?,
            item: (d.int("item", 0)?, d.word("item_model")?),
        })
    }

    pub(crate) fn object(&mut self, v: &Json, at: String) -> Result<Object, Error> {
        let mut d = Doc::new(v, at)?;
        d.get("name");
        let kind = Self::kind(&mut d)?;
        let flags = d.bits("flags")?;
        let mut task = Task::default();
        if let Some(mut t) = d.map("task")? {
            task = Self::task(&mut t)?;
            t.done(self);
        }
        let mut left = Vec::new();
        for (at, v) in d.list("tasks_left")? {
            let mut t = Doc::new(v, at)?;
            left.push((Self::task(&mut t)?, t.int("left_by", 0)?));
            t.done(self);
        }
        let o = Object {
            number: d.word("number")?,
            position: d.three("position")?,
            heading: d.float("heading", 0.0)?,
            hidden: d.yes("hidden")?,
            later: d.yes("later")?,
            gone: d.yes("gone")?,
            active: d.yes("processed")?,
            flags,
            left,
            task,
            condition: self.condition(&mut d, kind)?,
        };
        if o.number == 0 {
            return Err(format!("{}: has no number", d.path));
        }
        d.done(self);
        Ok(o)
    }

    pub(crate) fn materials(
        &mut self,
        d: &mut Doc<'_>,
        name: &'static str,
    ) -> Result<[f32; 4], Error> {
        let mut all = [0.0; 4];
        if let Some(mut d) = d.map(name)? {
            for (f, material) in all.iter_mut().zip(names::MATERIALS) {
                *f = d.float(material, 0.0)?;
            }
            d.done(self);
        }
        Ok(all)
    }

    pub(crate) fn item(&mut self, v: &Json, at: String) -> Result<Item, Error> {
        let mut d = Doc::new(v, at)?;
        let kind = Self::kind(&mut d)?;
        if !matches!(kind, Kind::Item | Kind::Loot | Kind::Tool) {
            return Err(format!("{}: no thing for the inventory", d.path));
        }
        let mut options = Options {
            name: self.text(&mut d, "name")?,
            story: d.int("story", 0)?,
            clickable: d.yes("clickable")?,
            process_when_visible: d.yes("process_when_visible")?,
            process_always: d.yes("process_always")?,
            weight: d.float("weight", 0.0)?,
            ..Options::default()
        };
        if kind != Kind::Item {
            options.value = d.float("value", 0.0)?;
        }
        if kind == Kind::Tool {
            options.tool = Some(Tool {
                alarm_systems: d.float("alarm_systems", 0.0)?,
                pick_locks: d.float("pick_locks", 0.0)?,
                pick_safes: d.float("pick_safes", 0.0)?,
                strength: d.float("strength", 0.0)?,
                volume: d.float("volume", 0.0)?,
                damaging: d.yes("damaging")?,
                applicability: self.materials(&mut d, "works_on")?,
                noise: self.materials(&mut d, "noise_on")?,
            });
        }
        let mut shares = [(0.0, 0); 3];
        let given = d.list("accomplices_shares")?;
        if given.len() > shares.len() {
            return Err(format!("{}: more than three accomplices", d.path));
        }
        for (s, (at, v)) in shares.iter_mut().zip(given) {
            let mut d = Doc::new(v, at)?;
            *s = (d.float("share", 0.0)?, d.who("accomplice")?);
            d.done(self);
        }
        let i = Item {
            number: d.int("number", 0)?,
            model: d.word("model")?,
            options,
            condition: self.condition(&mut d, kind)?,
            share: d.float("share", 1.0)?,
            shares,
        };
        d.done(self);
        Ok(i)
    }

    pub(crate) fn game(&mut self, mut d: Doc<'_>) -> Result<Game, Error> {
        let mut g = Game {
            clock: d.clock("clock")?,
            money: d.int("money", 0)?,
            level: d.int("level", 1)?,
            next_item: d.int("next_item_number", 1)?,
            ..Game::default()
        };
        for (at, v) in d.list("burglaries_done")? {
            let i = names::BURGLARY.iter().position(|&n| v == n);
            g.burglaries[i.ok_or_else(|| wrong(&at, "a burglary's name", v))?] = true;
        }
        for (name, list) in [("accomplices", &mut g.accomplices), ("cars", &mut g.cars)] {
            for (at, v) in d.list(name)? {
                list.push(who(v).ok_or_else(|| wrong(&at, "a number", v))?);
            }
        }
        for (at, v) in d.list("inventory")? {
            g.inventory.push(self.item(v, at)?);
        }
        d.done(self);
        Ok(g)
    }
}

/// A saved game from its JSON, and the names in it that mean nothing.
pub fn import(text: &str) -> Result<(Save, Vec<String>), Error> {
    let v: Json = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let mut d = Doc::new(&v, String::new())?;
    let (mut r, title, picture) = Reader::head(&mut d, FORMAT)?;
    let game = d.map("game")?.ok_or("no player's state (game)")?;
    let game = r.game(game)?;
    let mut camera = Camera::default();
    if let Some(mut c) = d.map("camera")? {
        camera = Camera {
            position: c.three("position")?,
            looks_at: c.three("looks_at")?,
            direction: c.three("direction")?,
            offset: c.three("offset")?,
            zoom: c.float("zoom", 1.0)?,
        };
        c.done(&mut r);
    }
    let mut objects = Vec::new();
    for (at, v) in d.list("objects")? {
        objects.push(r.object(v, at)?);
    }
    d.done(&mut r);
    Ok((
        Save {
            title,
            picture,
            game,
            objects,
            camera,
        },
        r.unknown,
    ))
}
