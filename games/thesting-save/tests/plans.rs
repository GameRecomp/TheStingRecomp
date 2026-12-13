// SPDX-License-Identifier: MIT
//! A plan made up here with every kind of task, parameter and dependency: as the original's file
//! and as JSON, and back.

use thesting_save::plan::{export, import, Dependency, List, Parameter, Person, Plan, Step};
use thesting_save::{names, picture, File, CAR};

fn parameters() -> Vec<Parameter> {
    use Parameter as P;
    vec![
        P::Surface(17),
        P::Position([1.5, -0.0, f32::MAX]),
        P::Radius(0.1),
        P::Object(99),
        P::Flag(-3),
        P::ActionName(b"T\xfcr".to_vec()),
        P::ActionCode(6, 12, 0),
        P::ActionCode(9, 0, 5),
        P::Number(-1),
        P::Time(1250),
        P::Time(-5),
        P::InventoryItem(63),
        P::CurrentActionCode,
        P::Sound(Vec::new()),
        P::RecordedActionCode(4, CAR, 0),
        P::RecordedActionCode(0, 7, -1),
        P::RecordedActionCode(5, 8, 2 << 8 | 0x40 | 3),
        P::RecordedActionCode(5, 8, 0x80),
        P::RecordedActionCode(5, 8, i32::MIN),
        P::RecordedObject(CAR),
        P::RecordedObject(5980),
        P::Camera([1.0, 2.0, 3.0], [4.0, 5.0, 6.0], [7.0, 8.0, f32::NAN]),
        P::Text(b"Hero0100".to_vec()),
    ]
}

fn plan() -> Plan {
    let steps = (-1..90).map(|action| Step {
        at: action * 1000,
        action,
        default: action % 2 == 0,
        critical: action % 3 == 0,
        parameters: if action % 10 == 0 {
            parameters()
        } else {
            Vec::new()
        },
    });
    let inner = List {
        tasks: vec![Step {
            at: -1,
            action: 57,
            default: true,
            critical: false,
            parameters: parameters().split_off(8),
        }],
        dependencies: vec![Dependency::default()],
    };
    let dependency = |yes: bool| Dependency {
        code: (7, 3, u32::from(yes)),
        flags: 0x8000_0081,
        values: 1,
        story: 3,
        suppress: yes,
        list: inner.clone(),
        during: vec![0, 4, -1],
        by_code: yes,
        by_timer: !yes,
        by_states: yes,
        by_flags: !yes,
        planned: yes,
        time: 61_000,
        tolerance: 500,
        again: !yes,
        states: vec![(0, yes), (4, !yes), (9, yes)],
    };
    let person = |number, tasks| Person {
        number,
        chosen: number == 6075,
        share: 0.25,
        tools: [(0, 0), (number as i32, 63), (0, 0)],
        tasks,
    };
    Plan {
        title: b"B\xf6rse\n(13/12/2026  18:45)".to_vec(),
        picture: Some(vec![77; picture::LEN]),
        burglary: 14,
        length: 86_399_000,
        car: 315,
        people: vec![
            person(
                6075,
                Some(List {
                    tasks: steps.collect(),
                    dependencies: vec![dependency(true), dependency(false)],
                }),
            ),
            person(5980, None),
            person(5981, Some(List::default())),
        ],
    }
}

#[test]
fn every_value_comes_back() {
    let bytes = plan().to_bytes();
    let read = Plan::from_bytes(&bytes).unwrap();
    assert!(read.to_bytes() == bytes);
    let text = export(&read, 1252, &|n| Some(format!("No. {n}")));
    let (back, unknown) = import(&text).unwrap();
    assert!(unknown.is_empty(), "{unknown:?}");
    assert!(back.to_bytes() == bytes);
    for part in [
        "\"burglary\": \"bank\"",
        "\"action\": \"walk_and_do\"",
        "{\"recorded_action\": {\"code\": \"crack\", \"object\": \"getaway_car\", \"with\": {\"person\": 0, \"tool\": 0}}",
        "\"with\": {\"person\": 2, \"loot\": 3}",
        "\"name\": \"No. 5980\"",
    ] {
        assert!(text.contains(part), "{part}");
    }
    // Either kind of file is told by what it says.
    assert!(matches!(File::import(&text), Ok((File::Plan(_), _))));
    assert!(matches!(File::from_bytes(&bytes), Ok(File::Plan(_))));
}

#[test]
fn a_changed_file_is_an_error_or_comes_back() {
    let bytes = plan().to_bytes();
    for cut in [0, 5, 70_000, bytes.len() - 1] {
        assert!(Plan::from_bytes(&bytes[..cut]).is_err(), "{cut}");
    }
    for at in picture::LEN + 60..bytes.len() {
        let mut b = bytes.clone();
        b[at] ^= 0x41;
        if let Ok(p) = Plan::from_bytes(&b) {
            assert!(p.to_bytes() == b, "{at}");
        }
    }
}

#[test]
fn errors_say_where() {
    let file = |rest: &str| {
        import(&format!(
            "{{\"format\": \"thesting-plan\", \"version\": 1, {rest}}}"
        ))
    };
    let task =
        |p: &str| format!("\"burglary\": 1, \"people\": [{{\"number\": 1, \"tasks\": [{{{p}}}]}}]");
    for (rest, want) in [
        ("\"length\": 5".into(), "no burglary"),
        ("\"burglary\": \"casino\"".into(), "burglary"),
        (task("\"action\": \"fly\""), "people[0].tasks[0].action"),
        (
            task("\"parameters\": [{\"numbr\": 1}]"),
            "people[0].tasks[0].parameters[0]",
        ),
        (
            task("\"parameters\": [{\"number\": \"x\"}]"),
            "people[0].tasks[0].parameters[0].number",
        ),
    ] {
        let e = file(&rest).unwrap_err();
        assert!(e.starts_with(want), "{e}");
    }
    let (_, unknown) = file(&task("\"parameters\": [{\"number\": 1, \"mens\": 2}]")).unwrap();
    assert_eq!(unknown, ["people[0].tasks[0].parameters[0].mens"]);
}

#[test]
fn the_names_are_different_ones() {
    let mut all: Vec<_> = names::ACTIONS.iter().filter(|n| !n.is_empty()).collect();
    let n = all.len();
    all.sort();
    all.dedup();
    assert_eq!(all.len(), n);
}
