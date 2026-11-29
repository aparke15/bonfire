//! Phase 0: confirm what a Proton game process looks like in /proc.
//!
//! Run while a game is running (Linux only):
//!   cargo run --bin procdump            # every process that looks like Wine/Proton or a .exe
//!   cargo run --bin procdump -- elden   # only processes whose exe/comm/cmdline contains "elden"
//!
//! For each match it prints what `savecore::process` sees today (the /proc/<pid>/exe basename)
//! next to /proc/<pid>/comm and argv[0] from /proc/<pid>/cmdline, then says which of them would
//! match each known game executable.

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    use std::fs;

    const HINTS: &[&str] = &[
        "eldenring.exe",
        "DarkSoulsIII.exe",
        "LiesofP-Win64-Shipping.exe",
        "sekiro.exe",
        "DarkSoulsRemastered.exe",
        "DarkSoulsII.exe",
        "armoredcore6.exe",
        "nightreign.exe",
    ];

    let filter = std::env::args().nth(1).map(|f| f.to_ascii_lowercase());
    let mut shown = 0;

    for entry in fs::read_dir("/proc")? {
        let Ok(entry) = entry else { continue };
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let dir = entry.path();
        let exe = fs::read_link(dir.join("exe"))
            .map(|p| p.display().to_string())
            .unwrap_or_else(|e| format!("<{e}>"));
        let comm = fs::read_to_string(dir.join("comm"))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let argv: Vec<String> = fs::read(dir.join("cmdline"))
            .unwrap_or_default()
            .split(|b| *b == 0)
            .filter(|p| !p.is_empty())
            .map(|p| String::from_utf8_lossy(p).into_owned())
            .collect();
        let argv0 = argv.first().cloned().unwrap_or_default();

        let haystack = format!("{exe} {comm} {}", argv.join(" ")).to_ascii_lowercase();
        let interesting = match &filter {
            Some(f) => haystack.contains(f),
            None => haystack.contains("wine") || haystack.contains("proton") || haystack.contains(".exe"),
        };
        if !interesting {
            continue;
        }
        shown += 1;

        println!("pid {pid}");
        println!("  exe     {exe}");
        println!("  comm    {comm}");
        println!("  argv[0] {argv0}");
        if argv.len() > 1 {
            println!("  argv    {}", argv[1..].join(" | "));
        }
        for hint in HINTS {
            let hint_l = hint.to_ascii_lowercase();
            let by_exe = basename(&exe) == hint_l;
            // comm is the kernel task name: at most 15 bytes.
            let by_comm = !comm.is_empty() && hint_l.starts_with(&comm.to_ascii_lowercase()) && comm.len() >= hint_l.len().min(15);
            let by_argv0 = basename(&argv0) == hint_l;
            if by_exe || by_comm || by_argv0 {
                println!("  MATCH {hint}: exe={by_exe} comm={by_comm} argv0={by_argv0}");
            }
        }
    }

    if shown == 0 {
        println!("no matching processes (is the game running?)");
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn basename(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_ascii_lowercase()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("procdump is Linux-only; Windows process names come from sysinfo and already match.");
}
