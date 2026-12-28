//! Headless match runner.
//!
//! Plays many seeded matches between named controllers, in parallel, and
//! prints win rates, a round-robin matrix, and per-move stats. Every match is
//! reproducible from a short recipe (controllers with their seeds, species,
//! match seed); `--recipes N` prints some, and `--p0/--p1` replays one.
//!
//! Examples:
//!   runner --matches 200
//!   runner --controllers rush,random --species blastoise,pikachu --csv out.csv
//!   runner --p0 rush:123 --p1 idle:456 --species pikachu,blastoise --seed 7

mod batch;
mod play;
mod registry;
mod report;

use clap::Parser;
use play::{MatchSpec, Seat};
use sim_core::data::{SPECIES, SpeciesId};
use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

#[derive(Parser, Debug)]
#[command(about = "Plays seeded matches between controllers and reports the results.")]
struct Args {
    /// Controllers in the round-robin, comma-separated [default: all]
    #[arg(long, value_delimiter = ',')]
    controllers: Vec<String>,

    /// The two species, fighter 0's first
    #[arg(long, value_delimiter = ',', default_values = ["pikachu", "blastoise"])]
    species: Vec<String>,

    /// Matches per pairing per side assignment (each pairing plays twice this)
    #[arg(long, default_value_t = 100)]
    matches: u32,

    /// Base match seed; match k of a pairing uses seed + k
    #[arg(long, default_value_t = 0)]
    seed: u64,

    /// Worker threads [default: one per core]
    #[arg(long)]
    threads: Option<usize>,

    /// Write one CSV row per match to this file
    #[arg(long)]
    csv: Option<PathBuf>,

    /// Print the recipes of the first N matches of each pairing
    #[arg(long, default_value_t = 0)]
    recipes: usize,

    /// Play a single match: fighter 0's controller as NAME:SEED
    #[arg(long, requires = "p1", value_parser = parse_seat)]
    p0: Option<Seat>,

    /// Fighter 1's controller as NAME:SEED (with --p0)
    #[arg(long, requires = "p0", value_parser = parse_seat)]
    p1: Option<Seat>,
}

/// Parses `NAME:SEED`, such as `rush:42`.
fn parse_seat(text: &str) -> Result<Seat, String> {
    let (name, seed) = text
        .split_once(':')
        .ok_or_else(|| format!("expected NAME:SEED, got {text:?}"))?;
    let seed = seed
        .parse()
        .map_err(|e| format!("bad seed {seed:?}: {e}"))?;
    Ok(Seat {
        controller: registry::find(name)?,
        seed,
    })
}

fn parse_species(name: &str) -> Result<SpeciesId, String> {
    SPECIES
        .iter()
        .position(|s| s.name.eq_ignore_ascii_case(name.trim()))
        .map(|i| SpeciesId(i as u16))
        .ok_or_else(|| {
            let valid: Vec<String> = SPECIES.iter().map(|s| s.name.to_lowercase()).collect();
            format!(
                "unknown species {name:?}; valid names: {}",
                valid.join(", ")
            )
        })
}

fn parse_species_pair(names: &[String]) -> Result<[SpeciesId; 2], String> {
    match names {
        [a, b] => Ok([parse_species(a)?, parse_species(b)?]),
        _ => Err(format!(
            "--species takes exactly two names, got {}",
            names.len()
        )),
    }
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Args) -> Result<(), String> {
    let species = parse_species_pair(&args.species)?;

    if let (Some(p0), Some(p1)) = (args.p0, args.p1) {
        let spec = MatchSpec {
            seats: [p0, p1],
            species,
            seed: args.seed,
        };
        report::print_single(&spec, &play::play(&spec));
        return Ok(());
    }

    if args.matches == 0 {
        return Err("--matches must be at least 1".to_owned());
    }
    let controllers: Vec<usize> = if args.controllers.is_empty() {
        (0..registry::ALL.len()).collect()
    } else {
        args.controllers
            .iter()
            .map(|n| registry::find(n))
            .collect::<Result<_, _>>()?
    };

    let plan = batch::plan(&controllers, species, args.matches, args.seed);
    let start = Instant::now();
    let (results, threads) = batch::run(&plan.jobs, args.threads)?;
    let elapsed = start.elapsed().as_secs_f64();

    println!(
        "{} controllers, {} vs {}, {} matches per pairing ({} per side), seeds from {}",
        controllers.len(),
        report::species_arg(species[0]),
        report::species_arg(species[1]),
        2 * args.matches,
        args.matches,
        args.seed
    );
    println!();
    let records = batch::records(&plan, &results);
    report::print_records(&plan, &records);
    println!();
    report::print_matrix(&plan, &records);
    println!();
    report::print_moves(&plan, &batch::move_lines(&plan, &results));
    if args.recipes > 0 {
        println!();
        report::print_recipes(&plan, &results, args.recipes);
    }

    if let Some(path) = &args.csv {
        let file = File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
        report::write_csv(&mut BufWriter::new(file), &plan, &results)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        println!();
        println!("Wrote {} rows to {}", results.len(), path.display());
    }

    let ticks: u64 = results.iter().map(|r| u64::from(r.ticks)).sum();
    let rate = ticks as f64 / elapsed.max(1e-9);
    println!();
    println!(
        "{} matches, {ticks} ticks in {elapsed:.2} s on {threads} threads: {:.2}M ticks/s ({:.2}M per thread)",
        results.len(),
        rate / 1e6,
        rate / 1e6 / threads as f64
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim_core::data::{BLASTOISE, PIKACHU};

    #[test]
    fn seats_parse_name_and_seed() {
        let seat = parse_seat("Rush:42").unwrap();
        assert_eq!(seat.controller, registry::find("rush").unwrap());
        assert_eq!(seat.seed, 42);
        assert!(parse_seat("rush").is_err());
        assert!(parse_seat("rush:x").is_err());
        assert!(parse_seat("nope:1").is_err());
    }

    #[test]
    fn species_parse_case_insensitively() {
        let names = vec!["Blastoise".to_owned(), "pikachu".to_owned()];
        assert_eq!(parse_species_pair(&names), Ok([BLASTOISE, PIKACHU]));
        assert!(parse_species_pair(&names[..1]).is_err());
        assert!(parse_species("missingno").is_err());
    }

    #[test]
    fn a_printed_recipe_replays_the_same_match() {
        let ids = vec![
            registry::find("rush").unwrap(),
            registry::find("random").unwrap(),
        ];
        let plan = batch::plan(&ids, [BLASTOISE, PIKACHU], 2, 5);
        let job = plan.jobs[3];
        let line = format!("runner {}", report::recipe(&job.spec));
        let args = Args::try_parse_from(line.split_whitespace()).unwrap();
        let spec = MatchSpec {
            seats: [args.p0.unwrap(), args.p1.unwrap()],
            species: parse_species_pair(&args.species).unwrap(),
            seed: args.seed,
        };
        assert_eq!(spec, job.spec);
        assert_eq!(play::play(&spec), play::play(&job.spec));
    }

    #[test]
    fn cli_definition_is_valid() {
        use clap::CommandFactory;
        Args::command().debug_assert();
    }
}
