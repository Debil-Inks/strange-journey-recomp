use std::path::PathBuf;
use std::process;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut rom_path: Option<PathBuf> = None;
    let mut out_dir: Option<PathBuf> = None;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--rom" => {
                i += 1;
                if i < args.len() {
                    rom_path = Some(PathBuf::from(&args[i]));
                }
            }
            "--out" => {
                i += 1;
                if i < args.len() {
                    out_dir = Some(PathBuf::from(&args[i]));
                }
            }
            _ => {}
        }
        i += 1;
    }

    let (Some(rom_path), Some(out_dir)) = (rom_path, out_dir) else {
        eprintln!("Usage: sj-recomp --rom <path-to-nds> --out <output-dir>");
        process::exit(1);
    };

    match sj_recomp::recompile_rom(&rom_path, &out_dir) {
        Ok(stats) => {
            println!(
                "Recompiled {} functions ({} instructions) into {} files at {}",
                stats.total_functions,
                stats.total_instructions,
                stats.files_written,
                out_dir.display()
            );
        }
        Err(e) => {
            eprintln!("Error: {}", e);
            process::exit(1);
        }
    }
}
