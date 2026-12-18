#![allow(unused_variables, unused_assignments, dead_code, unused_mut, unreachable_code, unreachable_patterns, non_snake_case)]

#[path = "../../../generated/mod.rs"]
mod generated;

use std::path::PathBuf;
use sj_runtime::frontend::{run, RunConfig};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut rom_path: Option<PathBuf> = None;
    let mut headless = false;
    let mut frames: u64 = 600;
    let mut screenshot_dir: Option<PathBuf> = None;
    let mut input_script: Option<String> = None;
    let mut scale: u32 = 2;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--rom" if i + 1 < args.len() => {
                rom_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--headless" => {
                headless = true;
                i += 1;
            }
            "--frames" if i + 1 < args.len() => {
                frames = args[i + 1].parse().unwrap_or(600);
                i += 2;
            }
            "--screenshot-dir" if i + 1 < args.len() => {
                screenshot_dir = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--input-script" if i + 1 < args.len() => {
                input_script = Some(args[i + 1].clone());
                i += 2;
            }
            "--scale" if i + 1 < args.len() => {
                scale = args[i + 1].parse().unwrap_or(2);
                i += 2;
            }
            "--help" | "-h" => {
                println!("strange-journey - Native PC Static Recompilation of Shin Megami Tensei: Strange Journey (USA)");
                println!("Usage: strange-journey [--rom <path.nds>] [--headless] [--frames N] [--screenshot-dir <dir>] [--input-script <spec>] [--scale N]");
                return;
            }
            other => {
                if rom_path.is_none() && other.ends_with(".nds") {
                    rom_path = Some(PathBuf::from(other));
                }
                i += 1;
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
    };

    if let Err(e) = run(config, generated::dispatch_arm9, generated::dispatch_arm7) {
        eprintln!("Runtime error: {}", e);
        std::process::exit(1);
    }
}
