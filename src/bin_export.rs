//! `texforge-export`: export a project's textures from the command line.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        print!("{}", texforge::export_cli::USAGE);
        return;
    }
    match texforge::export_cli::run(&args, None) {
        Ok(files) => {
            for f in files {
                println!("{}", f.display());
            }
        }
        Err(e) => {
            eprintln!("texforge-export: {e:#}");
            std::process::exit(1);
        }
    }
}
