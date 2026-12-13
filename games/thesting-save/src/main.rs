// SPDX-License-Identifier: MIT
//! `stsave`: The Sting!'s saved games outside the game.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use thesting_save::{json, Save};

const USAGE: &str = "stsave - The Sting!'s saved games

    stsave show FILE                 the name, the player's state and what there is of objects
    stsave check FILE                whether it can be read, and names in it that mean nothing
    stsave convert FROM TO [PAGE]    from the original's form (.gam) into JSON (.json) or back, by
                                     the files' names; PAGE: the texts' code page (1252; 1250 for
                                     Polish and Hungarian, 1251 for Russian)
    stsave diff A B                  the lines of the two's JSON that differ";

struct Loaded {
    save: Save,
    unknown: Vec<String>,
    text: Option<String>,
}

fn load(path: &Path) -> Result<Loaded, String> {
    let at = |e: String| format!("{}: {e}", path.display());
    let data = std::fs::read(path).map_err(|e| at(e.to_string()))?;
    if data.starts_with(b"GAME") {
        let save = Save::from_bytes(&data).map_err(at)?;
        return Ok(Loaded {
            save,
            unknown: Vec::new(),
            text: None,
        });
    }
    let text = String::from_utf8(data).map_err(|e| at(e.to_string()))?;
    let (save, unknown) = json::import(&text).map_err(at)?;
    Ok(Loaded {
        save,
        unknown,
        text: Some(text),
    })
}

fn show(s: &Save) {
    let mut brief = s.clone();
    brief.objects.clear();
    brief.picture = None;
    print!("{}", json::export(&brief, 1252, &|_| None));
    for kind in thesting_save::Kind::ALL {
        let n = s.objects.iter().filter(|o| o.condition.kind() == kind);
        println!("{:>6} {}", n.count(), kind.name());
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["show", file] => show(&load(Path::new(file))?.save),
        ["check", file] => {
            let l = load(Path::new(file))?;
            for name in &l.unknown {
                println!("{name}: no such name");
            }
            println!("{} objects, readable", l.save.objects.len());
        }
        ["convert", from, to] | ["convert", from, to, _] => {
            let page = args.get(3).map_or(Ok(1252), |p| p.parse());
            let page = page.map_err(|_| "the code page: a number")?;
            let l = load(Path::new(from))?;
            let to = PathBuf::from(to);
            let json = to
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("json"));
            let data = match (json, l.text) {
                (true, Some(text)) => text.into_bytes(),
                (true, None) => json::export(&l.save, page, &|_| None).into_bytes(),
                (false, _) => l.save.to_bytes(),
            };
            std::fs::write(&to, data).map_err(|e| format!("{}: {e}", to.display()))?;
        }
        ["diff", a, b] => {
            let [a, b] = [a, b].map(|p| {
                let mut s = load(Path::new(p))?.save;
                s.picture = None;
                Ok::<_, String>(json::export(&s, 1252, &|_| None))
            });
            let (a, b) = (a?, b?);
            let (mut a, mut b) = (a.lines(), b.lines());
            loop {
                match (a.next(), b.next()) {
                    (None, None) => break,
                    (x, y) if x == y => {}
                    (x, y) => {
                        println!("- {}", x.unwrap_or("").trim());
                        println!("+ {}", y.unwrap_or("").trim());
                    }
                }
            }
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
