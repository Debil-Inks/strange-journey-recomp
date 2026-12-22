#![allow(unused_variables, unused_assignments, dead_code, unused_mut, unreachable_code, unreachable_patterns, non_snake_case)]

#[path = "../../../generated/mod.rs"]
mod generated;

use std::path::PathBuf;
use sj_runtime::frontend::{run, RunConfig};

fn print_usage() {
    println!("strange-journey - Native PC Static Recompilation of Shin Megami Tensei: Strange Journey (USA)");
    println!(
        "Usage: strange-journey [--rom <path.nds>] [--headless] [--frames N] [--screenshot-dir <dir>] [--input-script <spec>] [--scale 1..5] [--3d-scale 1..4]"
    );
}

fn require_arg(args: &[String], idx: usize, flag: &str) -> String {
    if idx + 1 >= args.len() {
        eprintln!("Error: missing value for '{}'.", flag);
        print_usage();
        std::process::exit(2);
    }
    args[idx + 1].clone()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut rom_path: Option<PathBuf> = None;
    let mut headless = false;
    let mut frames: u64 = 600;
    let mut screenshot_dir: Option<PathBuf> = None;
    let mut input_script: Option<String> = None;
    let mut scale: Option<u32> = None;
    let mut res_3d: Option<u8> = None;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--rom" => {
                rom_path = Some(PathBuf::from(require_arg(&args, i, "--rom")));
                i += 2;
            }
            "--headless" => {
                headless = true;
                i += 1;
            }
            "--frames" => {
                let raw = require_arg(&args, i, "--frames");
                frames = match raw.parse::<u64>() {
                    Ok(n) if n > 0 => n,
                    _ => {
                        eprintln!("Error: invalid value '{}' for --frames (expected positive integer).", raw);
                        std::process::exit(2);
                    }
                };
                i += 2;
            }
            "--screenshot-dir" => {
                screenshot_dir = Some(PathBuf::from(require_arg(&args, i, "--screenshot-dir")));
                i += 2;
            }
            "--input-script" => {
                input_script = Some(require_arg(&args, i, "--input-script"));
                i += 2;
            }
            "--scale" => {
                let raw = require_arg(&args, i, "--scale");
                let parsed = match raw.parse::<u32>() {
                    Ok(n) if (1..=5).contains(&n) => n,
                    _ => {
                        eprintln!("Error: invalid value '{}' for --scale (expected integer 1..=5).", raw);
                        std::process::exit(2);
                    }
                };
                scale = Some(parsed);
                i += 2;
            }
            "--3d-scale" => {
                let raw = require_arg(&args, i, "--3d-scale");
                let parsed = match raw.parse::<u8>() {
                    Ok(n) if (1..=4).contains(&n) => n,
                    _ => {
                        eprintln!("Error: invalid value '{}' for --3d-scale (expected integer 1..=4).", raw);
                        std::process::exit(2);
                    }
                };
                res_3d = Some(parsed);
                i += 2;
            }
            "--help" | "-h" => {
                print_usage();
                return;
            }
            other if !other.starts_with('-') && rom_path.is_none() && other.ends_with(".nds") => {
                rom_path = Some(PathBuf::from(other));
                i += 1;
            }
            other => {
                eprintln!("Error: unrecognized argument '{}'.", other);
                print_usage();
                std::process::exit(2);
            }
        }
    }

    let rom_path = rom_path.unwrap_or_else(|| {
        PathBuf::from("Shin Megami Tensei - Strange Journey (USA).nds")
    });

    if !rom_path.exists() {
        eprintln!(
            "Error: ROM file not found at '{}'.\nPlease supply your legally obtained Shin Megami Tensei - Strange Journey (USA).nds via --rom <path>.",
            rom_path.display()
        );
        std::process::exit(1);
    }

    let config = RunConfig {
        rom_path,
        headless,
        frames,
        screenshot_dir,
        input_script,
        scale,
        res_3d,
    };

    if let Err(e) = run(config, generated::dispatch_arm9, generated::dispatch_arm7) {
        eprintln!("Runtime error: {}", e);
        std::process::exit(1);
    }
}
