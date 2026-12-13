// SPDX-License-Identifier: MIT
//! A saved game made up here with every kind of object and every value set: as the original's
//! file and as JSON, and back.

use thesting_save::{
    json, picture, Abilities, Camera, Condition, Dialog, Game, Item, Kind, Object, Options, Save,
    Task, Tool, PLAYER,
};

/// Another number each time, so that no two values can be mixed up.
struct Numbers(i32);

impl Numbers {
    fn int(&mut self) -> i32 {
        self.0 += 1;
        self.0
    }
    fn word(&mut self) -> u32 {
        self.int() as u32
    }
    fn float(&mut self) -> f32 {
        self.int() as f32 / 7.0
    }
    fn floats<const N: usize>(&mut self) -> [f32; N] {
        [0; N].map(|_| self.float())
    }
    fn text(&mut self) -> Vec<u8> {
        format!("Text\u{a0}{}", self.int())
            .chars()
            .map(|c| c as u8)
            .collect()
    }
    fn task(&mut self) -> Task {
        Task {
            since: self.int(),
            current: self.int(),
            default: self.int(),
            action: self.int(),
            target: self.word(),
            actor: PLAYER,
            item: (self.int(), self.word()),
        }
    }
    fn dialogs(&mut self) -> Vec<Dialog> {
        let one = |n: &mut Self, active| Dialog {
            active,
            always: !active,
            question: n.text(),
            answer: n.text(),
            on: b"2 , 3 , -4".to_vec(),
            off: b"5".to_vec(),
            always_on: b"6,7".to_vec(),
            always_off: b" 8 , 9".to_vec(),
            story: n.int(),
            coolness: n.int(),
            event: n.int(),
        };
        vec![one(self, true), Dialog::default(), one(self, false)]
    }
    fn condition(&mut self, kind: Kind, yes: bool) -> Condition {
        match kind {
            Kind::Item | Kind::Loot | Kind::Car => Condition::Nothing(kind),
            Kind::Tool => Condition::Tool(self.float()),
            Kind::Immobile => Condition::Immobile {
                open: yes,
                active: !yes,
                locked: yes,
            },
            Kind::CharacterA => Condition::Character(
                self.dialogs(),
                Abilities {
                    age: self.int(),
                    skillfulness: self.float(),
                    alarm_systems: self.float(),
                    weight: self.float(),
                    pick_locks: self.float(),
                    pick_safes: self.float(),
                    fighting: self.float(),
                    strength: self.float(),
                    crime_records: self.float(),
                    coolness: self.float(),
                },
            ),
            Kind::CharacterB | Kind::CharacterC => Condition::Other(kind, self.dialogs()),
            Kind::Door | Kind::Window => Condition::Opening {
                kind,
                open: yes,
                locked: !yes,
            },
        }
    }
    fn object(&mut self, kind: Kind, yes: bool) -> Object {
        Object {
            number: self.word(),
            position: self.floats(),
            heading: self.float(),
            hidden: yes,
            later: !yes,
            gone: yes,
            active: !yes,
            flags: 0x8000_00a5,
            left: vec![(self.task(), self.int()), (Task::default(), 0)],
            task: self.task(),
            condition: self.condition(kind, yes),
        }
    }
    fn item(&mut self, kind: Kind, yes: bool) -> Item {
        Item {
            number: self.int(),
            model: self.word(),
            options: Options {
                name: self.text(),
                story: self.int(),
                clickable: yes,
                process_when_visible: !yes,
                process_always: yes,
                weight: self.float(),
                value: if kind == Kind::Item {
                    0.0
                } else {
                    self.float()
                },
                tool: (kind == Kind::Tool).then(|| Tool {
                    alarm_systems: self.float(),
                    pick_locks: self.float(),
                    pick_safes: self.float(),
                    strength: self.float(),
                    volume: self.float(),
                    damaging: yes,
                    applicability: self.floats(),
                    noise: self.floats(),
                }),
            },
            condition: self.condition(kind, yes),
            share: self.float(),
            shares: [(self.float(), self.word()), (0.0, 0), (0.0, self.word())],
        }
    }
}

fn save() -> Save {
    let mut n = Numbers(0);
    let mut objects = Vec::new();
    let mut inventory = Vec::new();
    for yes in [true, false] {
        for kind in Kind::ALL {
            objects.push(n.object(kind, yes));
        }
        for kind in [Kind::Item, Kind::Loot, Kind::Tool] {
            inventory.push(n.item(kind, yes));
        }
    }
    // Numbers that are easily lost: not a number, below nothing, the smallest, a negative zero.
    objects[0].position = [f32::from_bits(0x7fc0_1234), f32::NEG_INFINITY, 1e-45];
    objects[1].position = [-0.0, f32::MAX, 0.1];
    objects[0].heading = -0.0;
    let mut burglaries = [false; thesting_save::BURGLARIES];
    burglaries.iter_mut().step_by(3).for_each(|b| *b = true);
    Save {
        title: b"B\xf6rse\n(13/12/2026  17:00)".to_vec(),
        picture: Some((0..picture::LEN).map(|i| (i / 9) as u8).collect()),
        game: Game {
            clock: 64_000_123,
            money: -5,
            level: 4,
            burglaries,
            accomplices: vec![5980, 5990],
            cars: vec![315],
            next_item: 12,
            inventory,
        },
        objects,
        camera: Camera {
            position: n.floats(),
            looks_at: n.floats(),
            direction: n.floats(),
            offset: n.floats(),
            zoom: n.float(),
        },
    }
}

fn names(n: u32) -> Option<String> {
    n.is_multiple_of(2).then(|| format!("Name \"{n}\""))
}

#[test]
fn every_value_comes_back() {
    let save = save();
    let bytes = save.to_bytes();
    // (As bytes: what is no number is never equal to itself.)
    assert_eq!(Save::from_bytes(&bytes).unwrap().to_bytes(), bytes);
    for page in [1250, 1251, 1252] {
        let text = json::export(&save, page, &names);
        let (back, unknown) = json::import(&text).unwrap();
        assert!(unknown.is_empty(), "{unknown:?}");
        assert!(back.to_bytes() == bytes, "code page {page}");
    }
    let text = json::export(&save, 1252, &names);
    for part in [
        "\"name\": \"Börse\"",
        "\"saved_at\": \"2026-12-13 17:00\"",
        "\"clock\": \"17:46:40.123\"",
        "\"actor\": \"player\"",
        "\"switches_on\": [2, 3, -4]",
        "\"makes_lasting\": \"6,7\"",
        "\"gas_station\"",
    ] {
        assert!(text.contains(part), "{part}");
    }
}

/// Without a picture, and with a title that is not as the game writes it.
#[test]
fn other_titles_come_back() {
    for title in [
        &b""[..],
        b"one line",
        b"two\nlines",
        b"a\nb\n(13/12/2026  17:00)",
    ] {
        let s = Save {
            title: title.to_vec(),
            picture: None,
            ..save()
        };
        let text = json::export(&s, 1252, &|_| None);
        let back = json::import(&text).unwrap().0;
        assert_eq!(back.title, title);
        assert_eq!(back.to_bytes(), s.to_bytes());
        assert_eq!(Save::from_bytes(&s.to_bytes()).unwrap().title, title);
    }
}

#[test]
fn a_changed_file_is_an_error_or_comes_back() {
    let bytes = save().to_bytes();
    for cut in [0, 3, 8, 100, 70_000, bytes.len() - 1] {
        assert!(Save::from_bytes(&bytes[..cut]).is_err(), "{cut}");
    }
    let picture = 60..picture::LEN;
    for at in (0..bytes.len()).filter(|i| !picture.contains(i)) {
        let mut b = bytes.clone();
        b[at] ^= 0x41;
        if let Ok(s) = Save::from_bytes(&b) {
            assert!(s.to_bytes() == b, "{at}");
        }
    }
}

#[test]
fn errors_say_where() {
    let start = "{\"format\": \"thesting-save\", \"version\": 1, \"game\": {";
    for (rest, want) in [
        ("\"money\": \"much\"}}", "game.money"),
        ("\"clock\": \"25:00\"}}", "game.clock"),
        (
            "\"burglaries_done\": [\"casino\"]}}",
            "game.burglaries_done[0]",
        ),
        ("}, \"objects\": [{\"number\": 1}]}", "objects[0]"),
        ("}, \"name\": \"Ж\"}", "name"),
        ("}, \"picture\": {\"png_base64\": \"?\"}}", "picture"),
    ] {
        let e = json::import(&format!("{start}{rest}")).unwrap_err();
        assert!(e.starts_with(want), "{e}");
    }
    let (save, unknown) = json::import(&format!("{start}\"mony\": 5}}}}")).unwrap();
    assert_eq!((save.game.money, unknown), (0, vec!["game.mony".into()]));
    assert!(json::import("{}").is_err());
}
