// SPDX-License-Identifier: MIT
//! `stsave`: The Sting!'s saved games and plans outside the game.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use thesting_save::File;

const USAGE: &str = "stsave - The Sting!'s saved games and plans

    stsave show FILE                 the name, the player's state and what there is of objects
    stsave check FILE                whether it can be read, and names in it that mean nothing
    stsave convert FROM TO [PAGE]    from the original's form (.gam, .pln) into JSON (.json) or
                                     back, by the files' names; PAGE: the texts' code page (1252; 1250 for
                                     Polish and Hungarian, 1251 for Russian)
    stsave diff A B                  the lines of the two's JSON that differ";

struct Loaded {
    file: File,
    unknown: Vec<String>,
    text: Option<String>,
}

fn load(path: &Path) -> Result<Loaded, String> {
    let at = |e: String| format!("{}: {e}", path.display());
    let data = std::fs::read(path).map_err(|e| at(e.to_string()))?;
    if File::is_original(&data) {
        let file = File::from_bytes(&data).map_err(at)?;
        return Ok(Loaded {
            file,
            unknown: Vec::new(),
            text: None,
        });
    }
    let text = String::from_utf8(data).map_err(|e| at(e.to_string()))?;
    let (file, unknown) = File::import(&text).map_err(at)?;
    Ok(Loaded {
        file,
        unknown,
        text: Some(text),
    })
}

fn without_picture(mut file: File) -> File {
    match &mut file {
        File::Save(s) => s.picture = None,
        File::Plan(p) => p.picture = None,
    }
    file
}

fn show(file: File) {
    let mut file = without_picture(file);
    let mut kinds = Vec::new();
    if let File::Save(s) = &mut file {
        for kind in thesting_save::Kind::ALL {
            let n = s.objects.iter().filter(|o| o.condition.kind() == kind);
            kinds.push((n.count(), kind.name()));
        }
        s.objects.clear();
    }
    print!("{}", file.export(1252, &|_| None));
    for (n, kind) in kinds {
        println!("{n:>6} {kind}");
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["show", file] => show(load(Path::new(file))?.file),
        ["check", file] => {
            let l = load(Path::new(file))?;
            for name in &l.unknown {
                println!("{name}: no such name");
            }
            match l.file {
                File::Save(s) => println!("a saved game, {} objects", s.objects.len()),
                File::Plan(p) => println!("a plan for {}", p.people.len()),
            }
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
                (true, None) => l.file.export(page, &|_| None).into_bytes(),
                (false, _) => l.file.to_bytes(),
            };
            std::fs::write(&to, data).map_err(|e| format!("{}: {e}", to.display()))?;
        }
        ["diff", a, b] => {
            let [a, b] = [a, b].map(|p| {
                let file = without_picture(load(Path::new(p))?.file);
                Ok::<_, String>(file.export(1252, &|_| None))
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
