//! Instant quitout: makes a running game quit to its title screen at once,
//! as if the player had chosen Quit Game from the menu. It is the first step
//! of the practice loop (quit out, quickload, continue).
//!
//! The game keeps a quit-to-title request in one of its "manager" objects;
//! setting it is all a quitout does (see [`games`] for where each game keeps
//! it). Finding the manager takes a scan of the game's code for a byte
//! pattern, done once per game process and cached in the [`Context`].
//!
//! Nothing is written unless a character is loaded: at the title screen or
//! while loading, the request could linger and fire later. A game running
//! with Easy Anti-Cheat is refused outright.
//!
//! A quickload that quits out first ([`quit_and_wait`]) then waits for the
//! title screen and for the game to finish writing its save on the way out:
//! restoring any earlier would be overwritten.

mod games;
mod pattern;
mod pe;

use crate::{
    context::{Context, Game},
    memory::ProcessMemory,
    process::{self, ProcessInfo},
    resolve, save_files,
};
use anyhow::{Context as _, bail};
use camino::Utf8PathBuf;
use games::{Address, Global, InGame, Spec};
use pattern::Pattern;
use pe::Image;
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant, SystemTime},
};

/// Timing for [`quit_and_wait`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuitoutPolicy {
    /// How often the game and its save files are checked.
    pub poll: Duration,
    /// Give up when the game hasn't reached the title screen after this.
    pub title_timeout: Duration,
    /// The save files must have stopped changing for this long.
    pub quiet: Duration,
    /// When the game hasn't written its save by the time it reaches the
    /// title screen, wait this long for it before going ahead.
    pub save_grace: Duration,
    /// Go ahead after this long at the title screen even if the save files
    /// keep changing (the restore's own read then waits for them).
    pub settle_timeout: Duration,
}

impl Default for QuitoutPolicy {
    fn default() -> Self {
        Self {
            poll: Duration::from_millis(100),
            title_timeout: Duration::from_secs(30),
            quiet: Duration::from_secs(1),
            save_grace: Duration::from_secs(5),
            settle_timeout: Duration::from_secs(15),
        }
    }
}

/// The games instant quitout supports, by manifest slug.
pub fn supported_games() -> Vec<&'static str> {
    games::SPECS.iter().map(|spec| spec.slug).collect()
}

pub fn is_supported(game_slug: &str) -> bool {
    games::spec(game_slug).is_some()
}

/// Where a game process keeps what quitout needs, found once per process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Resolved {
    slug: String,
    pid: u32,
    base: u64,
    pointer_size: u8,
    flag_global: u64,
    in_game_global: u64,
    /// The in-game field's offset, for the game's version.
    in_game_offset: u64,
}

/// The last game resolved; the context's clones share it.
pub(crate) type Cache = Arc<Mutex<Option<Resolved>>>;

/// Sets the game's quit-to-title request when a character is loaded.
/// Returns whether it did.
pub(crate) fn quit(ctx: &Context, game: Game<'_>) -> anyhow::Result<bool> {
    let name = &game.manifest.name;
    let spec = games::spec(&game.manifest.slug)
        .with_context(|| format!("instant quitout isn't available for {name}"))?;
    let processes = ctx.processes().running_processes()?;
    let pid = running_pid(game, &processes).with_context(|| format!("{name} isn't running"))?;
    let attached = Attached::new(ctx, game, spec, pid)?;
    if !attached.in_game()? {
        return Ok(false);
    }
    attached.request()?;
    Ok(true)
}

/// For a quickload: quits out when the game is supported, running (in
/// `processes`, the process table the caller has just read) and has a
/// character loaded, then waits for the title screen and the save the game
/// writes on the way. Returns whether it quit out; otherwise there was
/// nothing to wait for.
pub(crate) fn quit_and_wait(
    ctx: &Context,
    game: Game<'_>,
    processes: &[ProcessInfo],
) -> anyhow::Result<bool> {
    let Some(spec) = games::spec(&game.manifest.slug) else {
        return Ok(false);
    };
    let Some(pid) = running_pid(game, processes) else {
        return Ok(false);
    };
    let attached = Attached::new(ctx, game, spec, pid)?;
    if !attached.in_game()? {
        return Ok(false);
    }
    let policy = ctx.quitout_policy();
    let saves = SaveWatch::new(ctx, game)?;
    attached.request()?;

    let started = Instant::now();
    while attached.in_game()? {
        if started.elapsed() >= policy.title_timeout {
            bail!(
                "{} hadn't reached the title screen after {}s",
                game.manifest.name,
                policy.title_timeout.as_secs()
            );
        }
        thread::sleep(policy.poll);
    }
    saves.wait_until_written(policy);
    Ok(true)
}

fn running_pid(game: Game<'_>, processes: &[ProcessInfo]) -> Option<u32> {
    process::game_activity_from_processes(game.manifest, processes)
        .running_processes
        .first()
        .map(|process| process.pid)
}

/// A supported game's process, opened, with its globals found.
struct Attached {
    name: String,
    spec: &'static Spec,
    memory: Box<dyn ProcessMemory>,
    resolved: Resolved,
}

impl Attached {
    /// Opens the game's process `pid`; `spec` is the game's.
    fn new(ctx: &Context, game: Game<'_>, spec: &'static Spec, pid: u32) -> anyhow::Result<Self> {
        let name = game.manifest.name.clone();
        let memory = ctx.memory().open(pid)?;
        let modules = memory
            .modules()
            .with_context(|| format!("failed to list {name}'s modules"))?;
        if modules
            .iter()
            .any(|module| module.name.to_ascii_lowercase().contains("easyanticheat"))
        {
            bail!(
                "{name} is running with Easy Anti-Cheat, which instant quitout stays away from. \
                 Start the game without it (offline) to use it"
            );
        }
        let exe_names = game
            .manifest
            .ids
            .iter()
            .flat_map(|ids| &ids.proc)
            .map(|hint| hint.rsplit(['/', '\\']).next().unwrap_or(hint))
            .collect::<Vec<_>>();
        let module = modules
            .iter()
            .find(|module| {
                exe_names
                    .iter()
                    .any(|exe| module.name.eq_ignore_ascii_case(exe))
            })
            .with_context(|| format!("couldn't find {name}'s executable in its memory"))?;

        let cache = ctx.quitout_cache();
        let cached = cache.lock().unwrap().clone().filter(|resolved| {
            resolved.slug == spec.slug && resolved.pid == pid && resolved.base == module.base
        });
        let resolved = match cached {
            Some(resolved) => resolved,
            None => {
                let resolved = resolve(&name, spec, pid, memory.as_ref(), module.base)?;
                *cache.lock().unwrap() = Some(resolved.clone());
                resolved
            }
        };
        Ok(Self {
            name,
            spec,
            memory,
            resolved,
        })
    }

    fn in_game(&self) -> anyhow::Result<bool> {
        let manager = self.read_pointer(self.resolved.in_game_global)?;
        if manager == 0 {
            return Ok(false);
        }
        let field = manager + self.resolved.in_game_offset;
        Ok(match &self.spec.in_game {
            InGame::Pointer(_) | InGame::PointerByVersion { .. } => self.read_pointer(field)? != 0,
            InGame::Equals(_, value) => self.read_u32(field)? == *value,
        })
    }

    /// Sets the quit-to-title request.
    fn request(&self) -> anyhow::Result<()> {
        let manager = self.read_pointer(self.resolved.flag_global)?;
        if manager == 0 {
            bail!("{} isn't ready for a quitout yet", self.name);
        }
        self.memory
            .write(manager + self.spec.flag.offset, &[self.spec.flag_value])
            .with_context(|| format!("failed to write to {}'s memory", self.name))
    }

    fn read_pointer(&self, address: u64) -> anyhow::Result<u64> {
        if self.resolved.pointer_size == 4 {
            return self.read_u32(address).map(u64::from);
        }
        let mut bytes = [0u8; 8];
        self.read(address, &mut bytes)?;
        Ok(u64::from_le_bytes(bytes))
    }

    fn read_u32(&self, address: u64) -> anyhow::Result<u32> {
        let mut bytes = [0u8; 4];
        self.read(address, &mut bytes)?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn read(&self, address: u64, buf: &mut [u8]) -> anyhow::Result<()> {
        self.memory
            .read(address, buf)
            .with_context(|| format!("failed to read {}'s memory", self.name))
    }
}

/// Finds the spec's globals in the image at `base`.
fn resolve(
    name: &str,
    spec: &'static Spec,
    pid: u32,
    memory: &dyn ProcessMemory,
    base: u64,
) -> anyhow::Result<Resolved> {
    let image = pe::read_image(memory, base)?;
    let version = image
        .sections
        .iter()
        .find(|section| section.name == ".rsrc")
        .and_then(|section| {
            let mut bytes = vec![0u8; section.size.min(16 << 20) as usize];
            memory
                .read(base + u64::from(section.rva), &mut bytes)
                .ok()?;
            pe::file_version(&bytes)
        });
    let described = match version {
        Some([a, b, c, d]) => format!("{name} (file version {a}.{b}.{c}.{d})"),
        None => name.to_string(),
    };
    if image.pointer_size != spec.pointer_size {
        bail!(
            "{described} is a {}-bit build; instant quitout knows the {}-bit one",
            u32::from(image.pointer_size) * 8,
            u32::from(spec.pointer_size) * 8
        );
    }

    let code =
        read_code(memory, &image).with_context(|| format!("failed to read {name}'s code"))?;
    let unsupported = |global: &Global| {
        format!(
            "couldn't find {} in {described}; this version isn't supported yet",
            global.name
        )
    };
    let flag_global =
        locate(spec.flag.global, &code, &image).with_context(|| unsupported(spec.flag.global))?;
    let (in_game_global, in_game_offset) = match &spec.in_game {
        InGame::Pointer(field) | InGame::Equals(field, _) => (field.global, field.offset),
        InGame::PointerByVersion { global, offset } => {
            let version = version.with_context(|| format!("couldn't read {name}'s version"))?;
            (*global, offset(version))
        }
    };
    let in_game_global =
        locate(in_game_global, &code, &image).with_context(|| unsupported(in_game_global))?;
    Ok(Resolved {
        slug: spec.slug.to_string(),
        pid,
        base,
        pointer_size: image.pointer_size,
        flag_global,
        in_game_global,
        in_game_offset,
    })
}

/// The image's code sections: where each starts, and its bytes. Pages that
/// can't be read are left as zeros.
fn read_code(memory: &dyn ProcessMemory, image: &Image) -> anyhow::Result<Vec<(u64, Vec<u8>)>> {
    const CHUNK: usize = 1 << 20;
    const PAGE: usize = 1 << 12;
    let mut sections = Vec::new();
    let mut read_any = false;
    for section in image.sections.iter().filter(|section| section.is_code()) {
        let start = image.base + u64::from(section.rva);
        let size = u64::from(section.size).min(image.size.saturating_sub(u64::from(section.rva)));
        let mut bytes = vec![0u8; size as usize];
        for (index, chunk) in bytes.chunks_mut(CHUNK).enumerate() {
            let chunk_start = start + (index * CHUNK) as u64;
            if memory.read(chunk_start, chunk).is_ok() {
                read_any = true;
                continue;
            }
            // One unreadable page fails the whole read; take the rest.
            for (page_index, page) in chunk.chunks_mut(PAGE).enumerate() {
                if memory
                    .read(chunk_start + (page_index * PAGE) as u64, page)
                    .is_ok()
                {
                    read_any = true;
                } else {
                    page.fill(0);
                }
            }
        }
        sections.push((start, bytes));
    }
    if !read_any {
        bail!("no code section could be read");
    }
    Ok(sections)
}

/// The first of the global's locators that finds exactly one plausible
/// address: aligned, in one of the image's writable sections.
fn locate(global: &Global, code: &[(u64, Vec<u8>)], image: &Image) -> Option<u64> {
    global.locators.iter().find_map(|locator| {
        let pattern = Pattern::parse(locator.pattern);
        let mut found = BTreeSet::new();
        for (start, bytes) in code {
            for at in pattern.find_all(bytes) {
                let target = match locator.address {
                    Address::RipRelative(offset) => {
                        let instruction = at + offset;
                        let Some(disp) = bytes.get(instruction + 3..instruction + 7) else {
                            continue;
                        };
                        let disp = i32::from_le_bytes(disp.try_into().unwrap());
                        (start + instruction as u64 + 7).wrapping_add_signed(i64::from(disp))
                    }
                    Address::Absolute(offset) => {
                        let Some(address) = bytes.get(at + offset..at + offset + 4) else {
                            continue;
                        };
                        u64::from(u32::from_le_bytes(address.try_into().unwrap()))
                    }
                };
                if target % u64::from(image.pointer_size) == 0 && image.in_writable_section(target)
                {
                    found.insert(target);
                }
            }
        }
        (found.len() == 1).then(|| *found.first().unwrap())
    })
}

/// The game's save files, watched for the write a quitout makes.
struct SaveWatch {
    dirs: Vec<Utf8PathBuf>,
    patterns: Vec<String>,
    before: Fingerprint,
}

/// Path, size and modification time of each save file.
type Fingerprint = Vec<(Utf8PathBuf, u64, Option<SystemTime>)>;

impl SaveWatch {
    fn new(ctx: &Context, game: Game<'_>) -> anyhow::Result<Self> {
        let dirs = resolve::resolve_save_candidates(
            game.manifest,
            game.steam_app,
            None,
            ctx.environment(),
        )?
        .into_iter()
        .filter(|candidate| candidate.exists)
        .map(|candidate| Utf8PathBuf::from(candidate.path))
        .collect();
        let mut watch = Self {
            dirs,
            patterns: game.manifest.patterns.clone(),
            before: Vec::new(),
        };
        watch.before = watch.fingerprint();
        Ok(watch)
    }

    fn fingerprint(&self) -> Fingerprint {
        let mut files = Vec::new();
        for dir in &self.dirs {
            for path in save_files::list_save_files(dir, &self.patterns).unwrap_or_default() {
                let path = dir.join(path);
                let meta = std::fs::metadata(&path).ok();
                files.push((
                    path,
                    meta.as_ref().map_or(0, |meta| meta.len()),
                    meta.and_then(|meta| meta.modified().ok()),
                ));
            }
        }
        files
    }

    /// Returns once the save files have been quiet for `policy.quiet`, after
    /// the game wrote them or `policy.save_grace` passed without it.
    fn wait_until_written(&self, policy: QuitoutPolicy) {
        let at_title = Instant::now();
        let mut last = self.fingerprint();
        let mut last_change = at_title;
        let mut written = last != self.before;
        loop {
            let quiet = last_change.elapsed() >= policy.quiet;
            if quiet && (written || at_title.elapsed() >= policy.save_grace) {
                return;
            }
            if at_title.elapsed() >= policy.settle_timeout {
                return;
            }
            thread::sleep(policy.poll);
            let now = self.fingerprint();
            if now != last {
                written |= now != self.before;
                last = now;
                last_change = Instant::now();
            }
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
pub mod fake {
    //! A fake game process for tests: a 64-bit image with one code section
    //! that refers to two globals, and the managers they point to.

    use crate::memory::{MemoryProvider, Module, ProcessMemory};
    use std::{
        collections::BTreeMap,
        io,
        sync::{Arc, Mutex},
    };

    pub const BASE: u64 = 0x1_4000_0000;
    const TEXT_RVA: u32 = 0x1000;
    const DATA_RVA: u32 = 0x3000;
    const IMAGE_SIZE: u32 = 0x5000;
    const SECTION_SIZE: usize = 0x1000;
    const HEAP: u64 = 0x7000_0000;

    /// What the fake game looks like, and what was written to it.
    #[derive(Debug, Clone, Default)]
    pub struct FakeGame {
        pub exe: String,
        /// `(address, bytes)` regions.
        pub regions: BTreeMap<u64, Vec<u8>>,
        pub modules: Vec<Module>,
        pub writes: Vec<(u64, Vec<u8>)>,
        /// When the flag is set: the address to clear, simulating the game
        /// unloading the character.
        pub unload_on_write: Option<u64>,
        /// Refuse to open, with this message.
        pub refuse: Option<String>,
    }

    impl FakeGame {
        /// Dark Souls III with its menu and character managers in place;
        /// `in_game` sets the player pointer.
        pub fn ds3(in_game: bool) -> Self {
            // The code: a reference to each global, shaped like the patterns
            // (for WorldChrMan the second one: veeenu's fixes a displacement
            // byte that only fits the real game's layout).
            let menu_global = BASE + u64::from(DATA_RVA);
            let world_global = menu_global + 8;
            let mut text = vec![0xCCu8; SECTION_SIZE];
            let menu_at = 0x10usize;
            let menu = [
                0x48, 0x89, 0x15, 0, 0, 0, 0, 0x44, 0x8B, 0x82, 1, 2, 3, 4, 0x44, 0x8B, 0x8A, 5, 6,
                7, 8, 0x48, 0x8B, 0xC3,
            ];
            text[menu_at..menu_at + menu.len()].copy_from_slice(&menu);
            set_disp(&mut text, menu_at, menu_global);
            let world_at = 0x80usize;
            let world = [
                0x48, 0x8B, 0x0D, 0, 0, 0, 0, 0x45, 0x33, 0xC0, 0x48, 0x8D, 0x55, 0xE7, 0xE8, 0, 0,
                0, 0, 0x0F, 0x2F, 0x73, 0x70, 0x72, 0x0D, 0xF3, 0, 0, 0, 0, 0, 0, 0, 0, 0x0F, 0x11,
                0x43, 0x70,
            ];
            text[world_at..world_at + world.len()].copy_from_slice(&world);
            set_disp(&mut text, world_at, world_global);

            let menu_man = HEAP;
            let world_chr_man = HEAP + 0x1000;
            let player = HEAP + 0x2000;
            let mut data = vec![0u8; SECTION_SIZE];
            data[..8].copy_from_slice(&menu_man.to_le_bytes());
            data[8..16].copy_from_slice(&world_chr_man.to_le_bytes());
            let mut heap = vec![0u8; 0x3000];
            if in_game {
                heap[0x1080..0x1088].copy_from_slice(&player.to_le_bytes());
            }

            let mut game = Self {
                exe: "DarkSoulsIII.exe".into(),
                ..Self::default()
            };
            game.regions.insert(BASE, headers());
            game.regions.insert(BASE + u64::from(TEXT_RVA), text);
            game.regions.insert(BASE + u64::from(DATA_RVA), data);
            game.regions.insert(HEAP, heap);
            game.modules = vec![
                Module {
                    name: "ntdll.dll".into(),
                    base: 0x7FF0_0000_0000,
                },
                Module {
                    name: game.exe.clone(),
                    base: BASE,
                },
            ];
            game
        }

        /// Where DS3's quit request lands.
        pub fn ds3_flag() -> u64 {
            HEAP + 0x250
        }

        /// Where DS3's player pointer is.
        pub fn ds3_player() -> u64 {
            HEAP + 0x1080
        }

        pub fn read(&self, address: u64, buf: &mut [u8]) -> io::Result<()> {
            let (start, bytes) = self
                .regions
                .range(..=address)
                .next_back()
                .ok_or(io::ErrorKind::UnexpectedEof)?;
            let offset = (address - start) as usize;
            let source = bytes
                .get(offset..offset + buf.len())
                .ok_or(io::ErrorKind::UnexpectedEof)?;
            buf.copy_from_slice(source);
            Ok(())
        }

        fn write(&mut self, address: u64, data: &[u8]) -> io::Result<()> {
            let (start, bytes) = self
                .regions
                .range_mut(..=address)
                .next_back()
                .ok_or(io::ErrorKind::UnexpectedEof)?;
            let offset = (address - *start) as usize;
            bytes
                .get_mut(offset..offset + data.len())
                .ok_or(io::ErrorKind::UnexpectedEof)?
                .copy_from_slice(data);
            self.writes.push((address, data.to_vec()));
            if let Some(clear) = self.unload_on_write.take() {
                self.write(clear, &[0; 8])?;
                self.writes.pop();
            }
            Ok(())
        }
    }

    fn set_disp(text: &mut [u8], instruction: usize, target: u64) {
        let end = BASE + u64::from(TEXT_RVA) + instruction as u64 + 7;
        let disp = (target as i64 - end as i64) as i32;
        text[instruction + 3..instruction + 7].copy_from_slice(&disp.to_le_bytes());
    }

    /// DOS header, PE32+ headers and two sections: `.text` and `.data`.
    fn headers() -> Vec<u8> {
        let mut headers = vec![0u8; 0x400];
        headers[..2].copy_from_slice(b"MZ");
        headers[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        let nt = 0x80;
        headers[nt..nt + 4].copy_from_slice(b"PE\0\0");
        headers[nt + 6..nt + 8].copy_from_slice(&2u16.to_le_bytes()); // sections
        headers[nt + 20..nt + 22].copy_from_slice(&0xF0u16.to_le_bytes()); // optional size
        headers[nt + 24..nt + 26].copy_from_slice(&0x20Bu16.to_le_bytes()); // PE32+
        headers[nt + 24 + 56..nt + 24 + 60].copy_from_slice(&IMAGE_SIZE.to_le_bytes());
        let table = nt + 24 + 0xF0;
        let section = |headers: &mut Vec<u8>, at: usize, name: &[u8], rva: u32, flags: u32| {
            headers[at..at + name.len()].copy_from_slice(name);
            headers[at + 8..at + 12].copy_from_slice(&(SECTION_SIZE as u32).to_le_bytes());
            headers[at + 12..at + 16].copy_from_slice(&rva.to_le_bytes());
            headers[at + 36..at + 40].copy_from_slice(&flags.to_le_bytes());
        };
        section(&mut headers, table, b".text", TEXT_RVA, 0x6000_0020);
        section(&mut headers, table + 40, b".data", DATA_RVA, 0xC000_0040);
        headers
    }

    /// Opens the one fake game, whatever the pid. Clones share it.
    #[derive(Debug, Clone, Default)]
    pub struct FakeMemory(pub Arc<Mutex<FakeGame>>);

    impl FakeMemory {
        pub fn new(game: FakeGame) -> Self {
            Self(Arc::new(Mutex::new(game)))
        }

        pub fn game(&self) -> FakeGame {
            self.0.lock().unwrap().clone()
        }
    }

    impl MemoryProvider for FakeMemory {
        fn open(&self, _pid: u32) -> anyhow::Result<Box<dyn ProcessMemory>> {
            if let Some(message) = &self.0.lock().unwrap().refuse {
                anyhow::bail!("{message}");
            }
            Ok(Box::new(self.clone()))
        }
    }

    impl ProcessMemory for FakeMemory {
        fn read(&self, address: u64, buf: &mut [u8]) -> io::Result<()> {
            self.0.lock().unwrap().read(address, buf)
        }

        fn write(&self, address: u64, bytes: &[u8]) -> io::Result<()> {
            self.0.lock().unwrap().write(address, bytes)
        }

        fn modules(&self) -> anyhow::Result<Vec<Module>> {
            Ok(self.0.lock().unwrap().modules.clone())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{FakeGame, FakeMemory};
    use super::*;
    use crate::{
        memory::Module,
        test_support::{CountedProcesses, Fixture, process_named},
    };

    fn ctx(fixture: &Fixture, memory: &FakeMemory) -> Context {
        fixture
            .ctx_running("DarkSoulsIII.exe")
            .with_memory_provider(memory.clone())
    }

    #[test]
    fn quits_out_when_a_character_is_loaded() {
        let fixture = Fixture::ds3();
        let memory = FakeMemory::new(FakeGame::ds3(true));
        let ctx = ctx(&fixture, &memory);

        assert!(quit(&ctx, ctx.game("ds3").unwrap()).unwrap());

        assert_eq!(memory.game().writes, [(FakeGame::ds3_flag(), vec![1])]);
    }

    #[test]
    fn writes_nothing_at_the_title_screen() {
        let fixture = Fixture::ds3();
        let memory = FakeMemory::new(FakeGame::ds3(false));
        let ctx = ctx(&fixture, &memory);

        assert!(!quit(&ctx, ctx.game("ds3").unwrap()).unwrap());

        assert!(memory.game().writes.is_empty());
    }

    #[test]
    fn resolves_once_per_process() {
        let fixture = Fixture::ds3();
        let memory = FakeMemory::new(FakeGame::ds3(false));
        let ctx = ctx(&fixture, &memory);
        let game = ctx.game("ds3").unwrap();
        quit(&ctx, game).unwrap();
        let resolved = ctx.quitout_cache().lock().unwrap().clone().unwrap();
        assert_eq!(resolved.flag_global, fake::BASE + 0x3000);
        assert_eq!(resolved.in_game_global, fake::BASE + 0x3008);

        // With the code gone, only the cache can find the globals.
        memory
            .0
            .lock()
            .unwrap()
            .regions
            .insert(fake::BASE + 0x1000, vec![0xCC; 0x1000]);
        assert!(!quit(&ctx, game).unwrap());

        // Another process (here: another base) scans again, and fails.
        memory.0.lock().unwrap().modules[1].base += 0x1000;
        let error = format!("{:#}", quit(&ctx, game).unwrap_err());
        assert!(error.contains("executable headers"), "{error}");
    }

    #[test]
    fn refuses_a_game_with_easy_anti_cheat() {
        let fixture = Fixture::ds3();
        let mut game = FakeGame::ds3(true);
        game.modules.push(Module {
            name: "EasyAntiCheat_EOS.dll".into(),
            base: 0x7FF1_0000_0000,
        });
        let memory = FakeMemory::new(game);
        let ctx = ctx(&fixture, &memory);

        let error = format!("{:#}", quit(&ctx, ctx.game("ds3").unwrap()).unwrap_err());

        assert!(error.contains("Easy Anti-Cheat"), "{error}");
        assert!(memory.game().writes.is_empty());
    }

    #[test]
    fn explains_a_game_that_is_not_running_or_supported() {
        let fixture = Fixture::ds3();
        let memory = FakeMemory::new(FakeGame::ds3(true));
        let ctx = fixture.ctx().with_memory_provider(memory.clone());

        let error = format!("{:#}", quit(&ctx, ctx.game("ds3").unwrap()).unwrap_err());
        assert!(error.contains("isn't running"), "{error}");
        let error = format!("{:#}", quit(&ctx, ctx.game("ac6").unwrap()).unwrap_err());
        assert!(error.contains("isn't available"), "{error}");
        // A quickload just goes ahead.
        assert!(!quit_and_wait(&ctx, ctx.game("ds3").unwrap(), &[]).unwrap());
        assert!(!quit_and_wait(&ctx, ctx.game("ac6").unwrap(), &running("eldenring.exe")).unwrap());
    }

    fn running(exe: &str) -> Vec<ProcessInfo> {
        vec![process_named(exe)]
    }

    #[test]
    fn quitting_out_reads_the_process_table_once() {
        let fixture = Fixture::ds3();
        let memory = FakeMemory::new(FakeGame::ds3(true));
        let processes = CountedProcesses::running("DarkSoulsIII.exe");
        let ctx = fixture
            .ctx_with(processes.clone())
            .with_memory_provider(memory.clone());

        assert!(quit(&ctx, ctx.game("ds3").unwrap()).unwrap());
        assert_eq!(processes.reads(), 1);

        // The quickload's quitout is given the table it reads.
        let mut game = FakeGame::ds3(true);
        game.unload_on_write = Some(FakeGame::ds3_player());
        *memory.0.lock().unwrap() = game;
        let ctx = ctx.with_quitout_policy(QuitoutPolicy {
            poll: Duration::from_millis(5),
            quiet: Duration::from_millis(10),
            save_grace: Duration::from_millis(20),
            ..QuitoutPolicy::default()
        });
        assert!(
            quit_and_wait(&ctx, ctx.game("ds3").unwrap(), &running("DarkSoulsIII.exe")).unwrap()
        );
        assert_eq!(processes.reads(), 1);
    }

    #[test]
    fn a_pattern_finding_two_addresses_is_not_trusted() {
        let fixture = Fixture::ds3();
        let mut game = FakeGame::ds3(true);
        // A second copy of the MenuMan reference, pointing 8 bytes further.
        let text = game.regions.get_mut(&(fake::BASE + 0x1000)).unwrap();
        let copy = text[0x10..0x10 + 24].to_vec();
        text[0xC0..0xC0 + 24].copy_from_slice(&copy);
        let disp = i32::from_le_bytes(text[0xC3..0xC7].try_into().unwrap()) - 0xB0 + 8;
        text[0xC3..0xC7].copy_from_slice(&disp.to_le_bytes());
        let memory = FakeMemory::new(game);
        let ctx = ctx(&fixture, &memory);

        let error = format!("{:#}", quit(&ctx, ctx.game("ds3").unwrap()).unwrap_err());

        assert!(error.contains("couldn't find MenuMan"), "{error}");
        assert!(error.contains("isn't supported yet"), "{error}");
        assert!(memory.game().writes.is_empty());
    }

    #[test]
    fn waits_for_the_title_screen() {
        let fixture = Fixture::ds3();
        let mut game = FakeGame::ds3(true);
        game.unload_on_write = Some(FakeGame::ds3_player());
        let memory = FakeMemory::new(game);
        let ctx = ctx(&fixture, &memory).with_quitout_policy(QuitoutPolicy {
            poll: Duration::from_millis(5),
            title_timeout: Duration::from_secs(5),
            quiet: Duration::from_millis(20),
            save_grace: Duration::from_millis(40),
            settle_timeout: Duration::from_secs(5),
        });

        assert!(
            quit_and_wait(&ctx, ctx.game("ds3").unwrap(), &running("DarkSoulsIII.exe")).unwrap()
        );
        assert_eq!(memory.game().writes.len(), 1);
    }

    #[test]
    fn gives_up_when_the_title_screen_never_comes() {
        let fixture = Fixture::ds3();
        let memory = FakeMemory::new(FakeGame::ds3(true));
        let ctx = ctx(&fixture, &memory).with_quitout_policy(QuitoutPolicy {
            poll: Duration::from_millis(5),
            title_timeout: Duration::from_millis(30),
            ..QuitoutPolicy::default()
        });

        let error = format!(
            "{:#}",
            quit_and_wait(&ctx, ctx.game("ds3").unwrap(), &running("DarkSoulsIII.exe"))
                .unwrap_err()
        );

        assert!(error.contains("hadn't reached the title screen"), "{error}");
    }

    #[test]
    fn the_quiet_wait_ends_after_the_grace_without_a_save() {
        let fixture = Fixture::ds3();
        let ctx = fixture.ctx();
        let watch = SaveWatch::new(&ctx, ctx.game("ds3").unwrap()).unwrap();
        assert!(!watch.dirs.is_empty());
        let started = Instant::now();
        watch.wait_until_written(QuitoutPolicy {
            poll: Duration::from_millis(5),
            quiet: Duration::from_millis(10),
            save_grace: Duration::from_millis(60),
            ..QuitoutPolicy::default()
        });
        assert!(started.elapsed() >= Duration::from_millis(60));
    }
}
