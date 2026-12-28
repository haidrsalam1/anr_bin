//! Commands for the terminal: measuring a running game and comparing the results.
use anr_core::discovery;
use anr_core::launchers;
use anr_core::model::Game;
use anr_core::paths::Paths;
use anr_core::settings::Settings;
use anr_core::{bench, process};
use std::io::Write;
use std::time::Duration;

pub const HELP: &str = "\
anr_bin: install and manage ANR frame generation. Without arguments the window opens.

  --benchmark [GAME]       measure the running game and save the result
      --seconds N          length, 10 to 3600 (default 60)
      --label TEXT         name in the comparison (default: \"with ANR\" or \"without ANR\")
      --generation N       the game's own frame generation shows N frames for each rendered one (2 to 6)
  --benchmark-report [GAME]
                           compare the saved results
  --benchmark-setup        show the Steam launch option that lets MangoHud count the frames
  --version, --help

GAME is a name, a part of it, or a Steam app id. It can be left out if only one known game runs.";

/// Options of `--benchmark` and `--benchmark-report`.
#[derive(Debug, PartialEq)]
struct Request {
    game: Option<String>,
    seconds: u64,
    label: Option<String>,
    generation: Option<u32>,
}

fn parse(args: &[String]) -> Result<Request, String> {
    let mut request = Request { game: None, seconds: 60, label: None, generation: None };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--seconds" => {
                let seconds = value()?.parse().ok().filter(|s| (10..=3600).contains(s));
                request.seconds = seconds.ok_or("--seconds needs a number from 10 to 3600")?;
            }
            "--label" => request.label = Some(value()?.clone()),
            "--generation" => {
                let frames = value()?.parse().ok().filter(|n| (2..=6).contains(n));
                request.generation = Some(frames.ok_or("--generation needs a number from 2 to 6")?);
            }
            other if other.starts_with('-') => return Err(format!("unknown option {other}")),
            other if request.game.is_none() => request.game = Some(other.into()),
            other => return Err(format!("{other:?} is one argument too many. Put a name with spaces in quotes")),
        }
    }
    Ok(request)
}

/// The game that `wanted` names, or the only one that runs.
fn choose<'a>(games: &'a [Game], wanted: Option<&str>, runs: impl Fn(&Game) -> bool) -> Result<&'a Game, String> {
    let found: Vec<&Game> = match wanted {
        None => games.iter().filter(|g| runs(g)).collect(),
        Some(text) => {
            let lower = text.to_lowercase();
            let exact =
                |g: &&Game| g.name.to_lowercase() == lower || g.launchers.iter().any(|l| l.app_id.as_str() == text);
            match games.iter().find(exact) {
                Some(game) => vec![game],
                None => games.iter().filter(|g| g.name.to_lowercase().contains(&lower)).collect(),
            }
        }
    };
    match found.as_slice() {
        [game] => Ok(game),
        [] if wanted.is_none() => Err("no known game is running. Start the game first, or name it".into()),
        [] => Err("no installed game has this name or id".into()),
        many => {
            let names: Vec<&str> = many.iter().map(|g| g.name.as_str()).collect();
            Err(format!("more than one game fits: {}", names.join(", ")))
        }
    }
}

/// Runs a command of the terminal. `None` if the arguments ask for none, so that the window opens.
pub fn run(args: &[String], paths: &Paths, settings: &Settings) -> Option<Result<(), String>> {
    let (command, rest) = args.split_first()?;
    match command.as_str() {
        "--benchmark" => Some(measure(rest, paths, settings)),
        "--benchmark-report" => Some(report(rest, paths, settings)),
        "--benchmark-setup" => Some(setup(paths)),
        other if other.starts_with('-') => Some(Err(format!("unknown option {other}. See: anr_bin --help"))),
        _ => None,
    }
}

fn setup(paths: &Paths) -> Result<(), String> {
    let option = bench::launch_option(paths).map_err(|e| e.to_string())?;
    println!(
        "Install MangoHud, then add this to the launch options of the game in Steam. If there is already an option \
         with %command%, put the part before %command% in front of it:\n\n{option}\n\nRemove it after the \
         measurements. Without it, --benchmark still records the sensors and ANR's own count of the frames."
    );
    Ok(())
}

fn games(paths: &Paths, settings: &Settings) -> Vec<Game> {
    discovery::discover(&launchers::adapters(paths, settings), settings).games
}

fn measure(args: &[String], paths: &Paths, settings: &Settings) -> Result<(), String> {
    let request = parse(args)?;
    let games = games(paths, settings);
    let processes = process::list(&paths.proc);
    let runs = |g: &Game| g.exe_dir().is_some_and(|d| process::game_process(&processes, &d).is_some());
    let game = choose(&games, request.game.as_deref(), runs)?;
    let time = Duration::from_secs(request.seconds);
    let plan = bench::Plan { time, label: request.label, own_generation: request.generation };
    eprintln!("Measuring {} for {} seconds. Play the same scene in every measurement.", game.name, request.seconds);
    let run = bench::measure(paths, game, &plan, &mut |t| {
        eprint!("\r{:>4} s", t.as_secs());
        // Only a progress line; a closed terminal must not end the measurement.
        let _ = std::io::stderr().flush();
    });
    eprintln!();
    let run = run.map_err(|e| e.to_string())?;
    bench::save(paths, &run).map_err(|e| e.to_string())?;
    print!("{}", bench::describe(&run));
    if run.displayed.is_none() {
        println!("\nThe displayed frames were not counted. See: anr_bin --benchmark-setup");
    }
    let earlier = bench::load(paths, &game.id).map_err(|e| e.to_string())?;
    let base = earlier.iter().rev().find(|r| r.anr.is_none() && !r.optiscaler && r.label != run.label);
    for note in bench::advice(&run, base) {
        println!("- {note}");
    }
    Ok(())
}

fn report(args: &[String], paths: &Paths, settings: &Settings) -> Result<(), String> {
    let request = parse(args)?;
    let mut games = games(paths, settings);
    let load = |g: &Game| bench::load(paths, &g.id).map_err(|e| e.to_string());
    if request.game.is_none() {
        let mut measured = vec![];
        for game in games {
            if !load(&game)?.is_empty() {
                measured.push(game);
            }
        }
        if measured.is_empty() {
            return Err("nothing was measured yet. See: anr_bin --help".into());
        }
        games = measured;
    }
    let game = choose(&games, request.game.as_deref(), |_| true)?;
    print!("{}", bench::comparison(&load(game)?));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(text: &str) -> Vec<String> {
        text.split('|').map(str::to_owned).collect()
    }

    #[test]
    fn arguments() {
        let got = parse(&args("Dying Light 2|--seconds|30|--label|optimized ANR|--generation|2")).unwrap();
        let want = Request {
            game: Some("Dying Light 2".into()),
            seconds: 30,
            label: Some("optimized ANR".into()),
            generation: Some(2),
        };
        assert_eq!(got, want);
        for wrong in ["--seconds", "--seconds|5", "--seconds|x", "--generation|1", "--fast", "Dying|Light"] {
            assert!(parse(&args(wrong)).is_err(), "{wrong}");
        }
    }
}
