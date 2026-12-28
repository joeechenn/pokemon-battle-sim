//! Turns results into text tables, recipes and CSV rows.
//!
//! Floats appear only here, for printed percentages and seconds; nothing in
//! this module feeds back into a match.

use crate::batch::{MoveLine, Plan, Record};
use crate::play::{MOVE_SLOTS, MatchResult, MatchSpec};
use crate::registry;
use sim_core::TICKS_PER_SECOND;
use sim_core::data::{self, SpeciesId};
use sim_core::state::Outcome;
use std::io::{self, Write};

fn seconds(ticks: f64) -> f64 {
    ticks / f64::from(TICKS_PER_SECOND)
}

fn percent(part: u32, whole: u32) -> f64 {
    if whole == 0 {
        0.0
    } else {
        100.0 * f64::from(part) / f64::from(whole)
    }
}

/// Lowercase species name, as the command line accepts it.
pub fn species_arg(id: SpeciesId) -> String {
    data::species(id).name.to_lowercase()
}

/// Width of the longest controller name in the plan, for aligned columns.
fn name_width(plan: &Plan) -> usize {
    plan.controllers
        .iter()
        .map(|&c| registry::name(c).len())
        .max()
        .unwrap_or(0)
}

/// Command-line arguments that replay exactly this match, with `runner` or
/// the viewer.
pub fn recipe(spec: &MatchSpec) -> String {
    let [a, b] = spec.seats;
    format!(
        "--p0 {}:{} --p1 {}:{} --species {},{} --seed {}",
        registry::name(a.controller),
        a.seed,
        registry::name(b.controller),
        b.seed,
        species_arg(spec.species[0]),
        species_arg(spec.species[1]),
        spec.seed
    )
}

/// One line on how a match ended, e.g. `rush (Pikachu) wins in 21.3 s`.
pub fn describe(spec: &MatchSpec, result: &MatchResult) -> String {
    let length = seconds(f64::from(result.ticks));
    let hp = |i: usize| {
        percent(
            result.sides[i].hp.max(0) as u32,
            result.sides[i].max_hp.max(1) as u32,
        )
    };
    let summary = match result.outcome {
        Outcome::Winner(w) => {
            let w = usize::from(w);
            format!(
                "fighter {w} {} ({}) wins in {length:.1} s",
                registry::name(spec.seats[w].controller),
                data::species(spec.species[w]).name
            )
        }
        Outcome::Draw => format!("draw at {length:.1} s"),
    };
    format!("{summary}, HP {:.0}% vs {:.0}%", hp(0), hp(1))
}

pub fn print_records(plan: &Plan, records: &[Record]) {
    let w = name_width(plan);
    println!("Pairings (row controller's record; sides swap halfway)");
    for (&(row, col), r) in plan.pairings.iter().zip(records) {
        let avg = seconds(r.ticks as f64 / f64::from(r.matches().max(1)));
        println!(
            "  {:<w$} vs {:<w$}  W {:>5}  L {:>5}  D {:>5}  avg {avg:>4.1} s",
            registry::name(plan.controllers[row]),
            registry::name(plan.controllers[col]),
            r.wins,
            r.losses,
            r.draws,
        );
    }
}

/// Win and draw percentages of each row controller against each column
/// controller. The diagonal is a mirror match, where only the draw rate means
/// anything.
pub fn print_matrix(plan: &Plan, records: &[Record]) {
    let n = plan.controllers.len();
    let w = name_width(plan).max(4);
    let cell = 8;
    println!("Win % / draw % (row vs column)");
    print!("  {:<w$}", "");
    for &c in &plan.controllers {
        print!("{:>cell$}", registry::name(c));
    }
    println!();
    for row in 0..n {
        print!("  {:<w$}", registry::name(plan.controllers[row]));
        for col in 0..n {
            let key = (row.min(col), row.max(col));
            let p = plan
                .pairings
                .iter()
                .position(|&pair| pair == key)
                .expect("every pair is planned");
            let r = records[p];
            // The record is from the pairing's row side; flip it when this
            // table's row is the pairing's column.
            let wins = if row <= col { r.wins } else { r.losses };
            let draws = percent(r.draws, r.matches());
            let text = if row == col {
                format!("-/{draws:.0}")
            } else {
                format!("{:.0}/{draws:.0}", percent(wins, r.matches()))
            };
            print!("{text:>cell$}");
        }
        println!();
    }
}

pub fn print_moves(plan: &Plan, lines: &[MoveLine]) {
    let w = name_width(plan);
    println!("Moves (per controller and species)");
    println!(
        "  {:<w$}  {:<10} {:<12} {:>7} {:>7} {:>6} {:>10}",
        "", "species", "move", "casts", "hits", "hit %", "dmg/match"
    );
    for l in lines {
        let species = data::species(l.species);
        let mv = data::move_data(species.moves[l.slot]);
        println!(
            "  {:<w$}  {:<10} {:<12} {:>7} {:>7} {:>6.1} {:>10.0}",
            registry::name(plan.controllers[l.controller]),
            species.name,
            mv.name,
            l.stats.casts,
            l.stats.hits,
            percent(l.stats.hits, l.stats.casts),
            l.stats.damage as f64 / f64::from(l.matches.max(1)),
        );
    }
}

/// The first `n` matches of every pairing, each with its result.
pub fn print_recipes(plan: &Plan, results: &[MatchResult], n: usize) {
    println!("Recipes (first {n} per pairing)");
    for p in 0..plan.pairings.len() {
        let matches = plan
            .jobs
            .iter()
            .zip(results)
            .filter(|(job, _)| job.pairing == p)
            .take(n);
        for (job, result) in matches {
            println!(
                "  {}\n      {}",
                recipe(&job.spec),
                describe(&job.spec, result)
            );
        }
    }
}

/// One full report of a single match, for `--p0/--p1` runs.
pub fn print_single(spec: &MatchSpec, result: &MatchResult) {
    println!("{}", recipe(spec));
    println!("{}", describe(spec, result));
    for (i, side) in result.sides.iter().enumerate() {
        let species = data::species(spec.species[i]);
        for (slot, stats) in side.moves.iter().enumerate() {
            println!(
                "  fighter {i} {:<10} {:<12} casts {:>3}  hits {:>3}  damage {:>5}",
                species.name,
                data::move_data(species.moves[slot]).name,
                stats.casts,
                stats.hits,
                stats.damage
            );
        }
    }
}

/// One CSV row per match. Move columns are by slot, since the move names
/// differ per species.
pub fn write_csv(out: &mut impl Write, plan: &Plan, results: &[MatchResult]) -> io::Result<()> {
    write!(
        out,
        "seed,p0,p0_seed,p1,p1_seed,species0,species1,winner,ticks,hp0,max_hp0,hp1,max_hp1"
    )?;
    for side in 0..2 {
        for slot in 0..MOVE_SLOTS {
            write!(
                out,
                ",p{side}_move{slot}_casts,p{side}_move{slot}_hits,p{side}_move{slot}_damage"
            )?;
        }
    }
    writeln!(out)?;

    for (job, r) in plan.jobs.iter().zip(results) {
        let s = &job.spec;
        let winner = match r.outcome {
            Outcome::Winner(w) => w.to_string(),
            Outcome::Draw => "draw".to_owned(),
        };
        write!(
            out,
            "{},{},{},{},{},{},{},{},{},{},{},{},{}",
            s.seed,
            registry::name(s.seats[0].controller),
            s.seats[0].seed,
            registry::name(s.seats[1].controller),
            s.seats[1].seed,
            species_arg(s.species[0]),
            species_arg(s.species[1]),
            winner,
            r.ticks,
            r.sides[0].hp,
            r.sides[0].max_hp,
            r.sides[1].hp,
            r.sides[1].max_hp,
        )?;
        for side in &r.sides {
            for m in &side.moves {
                write!(out, ",{},{},{}", m.casts, m.hits, m.damage)?;
            }
        }
        writeln!(out)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::batch;
    use sim_core::data::{BLASTOISE, PIKACHU};

    #[test]
    fn csv_has_a_header_and_one_row_per_match() {
        let ids = vec![
            registry::find("rush").unwrap(),
            registry::find("idle").unwrap(),
        ];
        let p = batch::plan(&ids, [PIKACHU, BLASTOISE], 2, 0);
        let (results, _) = batch::run(&p.jobs, Some(1)).unwrap();
        let mut out = Vec::new();
        write_csv(&mut out, &p, &results).unwrap();
        let text = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 1 + p.jobs.len());
        let columns = lines[0].split(',').count();
        assert!(lines.iter().all(|l| l.split(',').count() == columns));
    }

    #[test]
    fn recipe_names_every_input() {
        let ids = vec![registry::find("rush").unwrap()];
        let p = batch::plan(&ids, [PIKACHU, BLASTOISE], 1, 42);
        let r = recipe(&p.jobs[0].spec);
        let [a, b] = p.jobs[0].spec.seats;
        assert_eq!(
            r,
            format!(
                "--p0 rush:{} --p1 rush:{} --species pikachu,blastoise --seed 42",
                a.seed, b.seed
            )
        );
    }
}
