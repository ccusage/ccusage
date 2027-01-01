use std::{
    fs::{self, File},
    io::{self, BufRead, BufReader},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::UNIX_EPOCH,
};

use serde::Deserialize;

use memchr::memmem::Finder;

use crate::{
    Diagnostics, ReportWindow, Result, TimestampMs,
    cli::{SharedArgs, environment::Environment, home},
    cli_error,
    fast::{FxHashMap, LinePrefilter},
    parse_ts_timestamp,
    usage_wire::Text,
};
use ccusage_adapter_common::{
    plan_reads, read_discovered_paths, read_discovered_paths_with_limit,
    visit_usage_files as visit_usage_files_in, visit_usage_files_with_threads,
};
use ccusage_core::{PruneBefore, profiler::CountedRead};

#[cfg(any(target_os = "linux", test))]
mod drvfs;
mod probe;
use probe::{ProbeWindow, combined_bound, probe_window};

pub(crate) fn claude_paths() -> Result<Vec<PathBuf>> {
    let (env_value, dirs) = match home::claude_config_dirs() {
        home::ClaudeConfigDirs::Env { value, dirs } => (Some(value), dirs),
        home::ClaudeConfigDirs::Default(dirs) => (None, dirs),
        home::ClaudeConfigDirs::NoHome => return Err(cli_error("home directory is not set")),
    };
    let paths: Vec<PathBuf> = dirs
        .into_iter()
        .filter(|path| path.join("projects").is_dir())
        .collect();
    if let Some(env_paths) = env_value
        && paths.is_empty()
    {
        return Err(cli_error(format!(
            "No valid Claude data directories found in CLAUDE_CONFIG_DIR. Expected each path to be a Claude config directory containing 'projects/', or the 'projects/' directory itself: {env_paths}"
        )));
    }
    Ok(paths)
}

#[cfg(test)]
pub(crate) fn usage_files(
    paths: &[PathBuf],
    project_filter: Option<&str>,
    diagnostics: &Diagnostics,
) -> Vec<PathBuf> {
    let mut files = Vec::new();
    visit_usage_files(
        paths,
        project_filter,
        false,
        &mut |path| files.push(path),
        diagnostics,
    );
    files.sort_by(|left, right| usage_file_order(left, right));
    files
}

const WALK_THREADS_ENV: &str = "CCUSAGE_WALK_THREADS";
const LATENCY_BOUND_THREADS: usize = 16;

// NOTE(2026-12-09): Listing a 9P or SMB root waits on one round trip per directory, about 1.8 ms on WSL2 drvfs, so the walk lists directories ahead on several threads there. Local roots stay serial because they gained nothing. CCUSAGE_WALK_THREADS overrides the count.
fn usage_walk_threads(roots: &[PathBuf], single_thread: bool) -> usize {
    if single_thread {
        return 1;
    }
    Environment::current()
        .var_os(WALK_THREADS_ENV)
        .and_then(|value| value.to_str()?.trim().parse().ok())
        .unwrap_or_else(|| latency_bound_threads(roots))
}

fn latency_bound_threads(roots: &[PathBuf]) -> usize {
    if roots
        .iter()
        .any(|root| ccusage_adapter_common::is_latency_bound(root))
    {
        LATENCY_BOUND_THREADS
    } else {
        1
    }
}

pub(crate) fn visit_usage_files(
    paths: &[PathBuf],
    project_filter: Option<&str>,
    single_thread: bool,
    visit: &mut dyn FnMut(PathBuf),
    diagnostics: &Diagnostics,
) {
    let roots = projects_roots(paths);
    let walk_threads = usage_walk_threads(&roots, single_thread);
    let mut filtered_visit = |file: PathBuf| {
        if project_filter.is_none_or(|filter| {
            extract_project(&file, containing_projects_root(&file, &roots)) == filter
        }) {
            visit(file);
        }
    };
    // NOTE(2026-12-24, #2798): A project can link to another project's transcript. Establish ownership before filtering so project totals agree with the unfiltered report.
    visit_usage_files_with_threads(&roots, walk_threads, &mut filtered_visit, diagnostics);
}

pub(crate) fn projects_roots(config_dirs: &[PathBuf]) -> Vec<PathBuf> {
    config_dirs
        .iter()
        .map(|config_dir| config_dir.join("projects"))
        .collect()
}

// NOTE(2026-11-20, #2374): CLAUDE_CONFIG_DIR can list a config directory and one of its descendants. The deepest root keeps a transcript attributed to its own config directory.
pub(crate) fn containing_projects_root<'a>(
    file: &Path,
    projects_roots: &'a [PathBuf],
) -> Option<&'a Path> {
    projects_roots
        .iter()
        .map(PathBuf::as_path)
        .filter(|root| file.starts_with(root))
        .max_by_key(|root| root.components().count())
}

#[cfg(test)]
pub(crate) fn fixture_projects_root(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .find(|ancestor| ancestor.file_name().is_some_and(|name| name == "projects"))
        .map(Path::to_path_buf)
}

pub(crate) fn usage_file_order(left: &Path, right: &Path) -> std::cmp::Ordering {
    left.as_os_str().cmp(right.as_os_str())
}

const TAIL_PROBE_BYTES: u64 = 16 * 1024;
const PROBE_READ_LIMIT: u64 = 1024 * 1024;
const RETAINED_PROBE_BYTES: usize = 64 * 1024;
const HEAD_PROBE_BYTES: u64 = 64 * 1024;
const WALK_BACKLOG: usize = 1024;
const WALK_BATCH: usize = 64;

pub(super) struct SinceFiles<T> {
    pub(super) kept: Vec<(PathBuf, T)>,
    pub(super) pruned: Vec<(PathBuf, i64)>,
}

pub(super) fn paths_only(pruned: Vec<(PathBuf, i64)>) -> Vec<PathBuf> {
    pruned.into_iter().map(|(path, _)| path).collect()
}

// NOTE(2026-09-25, #1794): Claude Code appends session JSONL, and a transcript can record a session ID different from its directory. Keep related transcripts together when pruning by mtime so a replay still has its parent.
pub(super) fn read_usage_files_since<T: Send>(
    paths: &[PathBuf],
    project_filter: Option<&str>,
    diagnostics: &Diagnostics,
    shared: &SharedArgs,
    now: TimestampMs,
    read: impl Fn(&PathBuf) -> T + Sync,
) -> SinceFiles<T> {
    let roots = projects_roots(paths);
    let threshold = prune_threshold(shared, now);
    #[cfg(target_os = "linux")]
    let site = drvfs::report_site(
        shared.single_thread,
        threshold,
        &roots,
        Path::new("/proc/self/mountinfo"),
    );
    #[cfg(not(target_os = "linux"))]
    let site = ProbeSite::for_run(shared.single_thread);
    let result = read_files_since_at(
        site,
        shared.single_thread,
        threshold,
        &roots,
        |visit| {
            visit_usage_files(
                paths,
                project_filter,
                shared.single_thread,
                visit,
                diagnostics,
            );
        },
        read,
    );
    record_pruned(&result.pruned, diagnostics);
    result
}

pub(super) fn read_statusline_files<T: Send>(
    roots: &[PathBuf],
    diagnostics: &Diagnostics,
    today: &SharedArgs,
    now: TimestampMs,
    read: impl Fn(&PathBuf) -> T + Sync,
) -> SinceFiles<T> {
    read_files_since_at(
        ProbeSite::for_statusline(today.single_thread),
        today.single_thread,
        prune_threshold(today, now),
        roots,
        |visit| visit_usage_files_in(roots, visit, diagnostics),
        read,
    )
}

fn prune_threshold(shared: &SharedArgs, now: TimestampMs) -> Option<PruneBefore> {
    ReportWindow::from_shared(shared).prune_before(now)
}

fn record_pruned(pruned: &[(PathBuf, i64)], diagnostics: &Diagnostics) {
    for (file, _) in pruned {
        diagnostics.skip_stale(file);
    }
}

pub(super) fn select_usage_files(
    files: Vec<PathBuf>,
    shared: &SharedArgs,
    roots: &[PathBuf],
    diagnostics: &Diagnostics,
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let threshold = prune_threshold(shared, shared.clock.now().into());
    if threshold.is_none() {
        return (files, Vec::new());
    }
    let selected = read_remaining_since(files, roots, shared.single_thread, threshold, |_| ());
    record_pruned(&selected.pruned, diagnostics);
    (
        selected.kept.into_iter().map(|(file, ())| file).collect(),
        paths_only(selected.pruned),
    )
}

pub(super) fn widen<T: Send>(
    pending: &mut Vec<(PathBuf, i64)>,
    roots: &[PathBuf],
    single_thread: bool,
    threshold: Option<PruneBefore>,
    read: impl Fn(&PathBuf) -> T + Sync,
) -> Vec<(PathBuf, T)> {
    let paths = pending
        .extract_if(.., |(_, bound)| {
            threshold.is_none_or(|cutoff| !cutoff.is_stale(*bound))
        })
        .map(|(file, _)| file)
        .collect::<Vec<_>>();
    if paths.is_empty() {
        return Vec::new();
    }
    let next = read_remaining_since(paths, roots, single_thread, threshold, read);
    pending.extend(next.pruned);
    next.kept
}

fn read_remaining_since<T: Send>(
    remaining: Vec<PathBuf>,
    roots: &[PathBuf],
    single_thread: bool,
    threshold: Option<PruneBefore>,
    read: impl Fn(&PathBuf) -> T + Sync,
) -> SinceFiles<T> {
    let mut files = remaining.into_iter();
    read_files_since_at(
        ProbeSite::for_run(single_thread),
        single_thread,
        threshold,
        roots,
        |visit| files.by_ref().for_each(visit),
        read,
    )
}

#[derive(Clone, Copy)]
enum ProbeSite {
    Walker,
    Readers,
    BeforeRead,
}

impl ProbeSite {
    const fn for_statusline(single_thread: bool) -> Self {
        if cfg!(target_os = "linux") && !single_thread {
            Self::BeforeRead
        } else {
            Self::for_run(single_thread)
        }
    }

    // NOTE(2026-12-26, #2646): A Windows real-time scanner can delay each first open. Probing on the walker serializes those waits across all readers.
    const fn for_run(single_thread: bool) -> Self {
        if cfg!(windows) && !single_thread {
            Self::Readers
        } else {
            Self::Walker
        }
    }
}

fn read_files_since_at<T: Send>(
    site: ProbeSite,
    single_thread: bool,
    threshold: Option<PruneBefore>,
    projects_roots: &[PathBuf],
    discover: impl FnMut(&mut dyn FnMut(PathBuf)) + Send,
    read: impl Fn(&PathBuf) -> T + Sync,
) -> SinceFiles<T> {
    let Some(threshold) = threshold else {
        return SinceFiles {
            kept: read_discovered_paths(single_thread, discover, read),
            pruned: Vec::new(),
        };
    };
    let (mut kept, discovered) = match site {
        ProbeSite::Walker => {
            probe_beside_walk(single_thread, threshold, projects_roots, discover, &read)
        }
        ProbeSite::Readers => probe_in_readers(
            single_thread,
            usize::MAX,
            threshold,
            projects_roots,
            discover,
            &read,
        ),
        ProbeSite::BeforeRead => {
            // NOTE(2026-12-26): Probing on every core raises CPU time on large Linux histories. Sharing the same limit with parsing slows down sessions where most files are recent.
            let (files, discovered) = probe_in_readers(
                single_thread,
                4,
                threshold,
                projects_roots,
                discover,
                &|_| (),
            );
            let mut files = files.into_iter().map(|(path, ())| path);
            let kept =
                read_discovered_paths(single_thread, |visit| files.by_ref().for_each(visit), &read);
            (kept, discovered)
        }
    };
    if kept.len() == discovered.len() {
        return SinceFiles {
            kept,
            pruned: Vec::new(),
        };
    }
    if kept.is_empty() {
        // NOTE(2026-12-26): When every file is stale we have not resolved session links. Reconsider all files together if the window can reach any of them.
        let latest = discovered
            .iter()
            .filter_map(|(_, bound, _)| *bound)
            .fold(i64::MIN, combined_bound);
        return SinceFiles {
            kept,
            pruned: discovered
                .into_iter()
                .map(|(file, _, _)| (file, latest))
                .collect(),
        };
    }

    let (mut revived, pruned) = {
        let _span = ccusage_core::profiler::span("claude.session_groups");
        let mut sessions = SessionGroups::default();
        let groups = discovered
            .into_iter()
            .map(|(file, bound, recorded_session)| {
                let recorded_session =
                    recorded_session.unwrap_or_else(|| first_recorded_session_id(&file));
                let group = sessions.file(&file, recorded_session.as_deref(), projects_roots);
                (file, bound, group)
            })
            .collect::<Vec<_>>();
        // NOTE(2026-12-26): A newly admitted file can revive the whole session. Give all linked paths the latest bound in their group.
        let mut bounds = vec![Some(i64::MIN); sessions.parents.len()];
        for (_, bound, group) in &groups {
            let latest = &mut bounds[sessions.root(*group)];
            *latest = latest.zip(*bound).map(|(a, b)| combined_bound(a, b));
        }
        let mut revived = Vec::new();
        let mut pruned = Vec::new();
        for (file, bound, group) in groups {
            if bound.is_some() {
                match bounds[sessions.root(group)] {
                    Some(limit) => pruned.push((file, limit)),
                    None => revived.push(file),
                }
            }
        }
        (revived, pruned)
    };
    kept.extend(read_discovered_paths(
        single_thread,
        |visit| revived.drain(..).for_each(visit),
        read,
    ));
    SinceFiles { kept, pruned }
}

type Discovered = (PathBuf, Option<i64>, Option<Option<String>>);

fn probe_in_readers<T: Send>(
    single_thread: bool,
    limit: usize,
    threshold: PruneBefore,
    projects_roots: &[PathBuf],
    discover: impl FnMut(&mut dyn FnMut(PathBuf)) + Send,
    read: &(impl Fn(&PathBuf) -> T + Sync),
) -> (Vec<(PathBuf, T)>, Vec<Discovered>) {
    // NOTE(2026-12-29): StaleProbe needs 32-byte alignment on x86-64. Wine 11 can place Windows thread-local storage on a narrower boundary.
    type ProbeSlot = std::cell::RefCell<Option<Box<StaleProbe>>>;
    const _: () = assert!(align_of::<ProbeSlot>() <= align_of::<usize>());
    thread_local! {
        static PROBE: ProbeSlot = const { ProbeSlot::new(None) };
    }
    let probed = read_discovered_paths_with_limit(single_thread, limit, discover, |file| {
        let (bound, recorded_session) = PROBE.with_borrow_mut(|probe| {
            let probe = probe.get_or_insert_with(|| Box::new(StaleProbe::new(threshold)));
            probe.threshold = threshold;
            let (live, session) =
                ccusage_core::profile!("claude.stale_probe", probe.file(file, projects_roots));
            probe.release_grown_buffers();
            ((!live).then_some(probe.upper_bound), session)
        });
        (bound, recorded_session, bound.is_none().then(|| read(file)))
    });
    let mut kept = Vec::new();
    // NOTE(2026-12-04, #2487): Collecting a mapped `vec::IntoIter` into smaller items reuses its allocation. Splitting in a loop instead held a second list of every discovered file at the peak.
    let discovered = probed
        .into_iter()
        .map(|(file, (bound, recorded_session, loaded))| {
            if let Some(loaded) = loaded {
                kept.push((file.clone(), loaded));
            }
            (file, bound, recorded_session)
        })
        .collect();
    (kept, discovered)
}

// NOTE(2026-11-20, #2355): Stat'ing and probing from the parallel readers contends in the kernel. The walker checks each mtime and probes stale files before queuing; live files' session probes run serially after parsing.
fn probe_beside_walk<T: Send>(
    single_thread: bool,
    threshold: PruneBefore,
    projects_roots: &[PathBuf],
    discover: impl FnMut(&mut dyn FnMut(PathBuf)) + Send,
    read: &(impl Fn(&PathBuf) -> T + Sync),
) -> (Vec<(PathBuf, T)>, Vec<Discovered>) {
    let mut discovered = Vec::new();
    let mut probe = StaleProbe::new(threshold);
    let kept = walk_beside(single_thread, discover, |files| {
        read_discovered_paths(
            single_thread,
            |visit| {
                files(&mut |file| {
                    let (live, recorded_session) = ccusage_core::profile!(
                        "claude.stale_probe",
                        probe.file(&file, projects_roots)
                    );
                    if live {
                        visit(file.clone());
                    }
                    discovered.push((file, (!live).then_some(probe.upper_bound), recorded_session));
                });
            },
            read,
        )
    });
    (kept, discovered)
}

// NOTE(2026-11-21): Directory reads and stale-file probes are both blocking syscalls on one thread. Walking on its own thread overlaps them. Paths cross in batches because one wake-up per path cost macOS more than the overlap saved.
fn walk_beside<R>(
    single_thread: bool,
    mut discover: impl FnMut(&mut dyn FnMut(PathBuf)) + Send,
    consume: impl FnOnce(&mut dyn FnMut(&mut dyn FnMut(PathBuf))) -> R,
) -> R {
    let Some(walker) = plan_reads(single_thread, 1, None).and_then(|mut plan| plan.take_slot())
    else {
        return consume(&mut discover);
    };
    thread::scope(|scope| {
        let (sender, batches) = mpsc::sync_channel::<Vec<PathBuf>>(WALK_BACKLOG / WALK_BATCH);
        walker.spawn(scope, move || {
            let mut batch = Vec::with_capacity(WALK_BATCH);
            discover(&mut |file| {
                batch.push(file);
                if batch.len() == WALK_BATCH {
                    let _ = sender.send(std::mem::replace(
                        &mut batch,
                        Vec::with_capacity(WALK_BATCH),
                    ));
                }
            });
            let _ = sender.send(batch);
        });
        consume(&mut |visit| batches.iter().flatten().for_each(&mut *visit))
    })
}

#[derive(Default)]
struct SessionGroups {
    ids: FxHashMap<String, usize>,
    parents: Vec<usize>,
}

impl SessionGroups {
    fn file(&mut self, file: &Path, recorded: Option<&str>, projects_roots: &[PathBuf]) -> usize {
        let (path_session, _) =
            extract_session_parts(file, containing_projects_root(file, projects_roots));
        let group = self.id(&path_session);
        if let Some(recorded) = recorded {
            let recorded = self.id(recorded);
            self.union(group, recorded);
        }
        group
    }

    fn id(&mut self, session: &str) -> usize {
        if let Some(&id) = self.ids.get(session) {
            return id;
        }
        let id = self.parents.len();
        self.parents.push(id);
        self.ids.insert(session.to_string(), id);
        id
    }

    fn root(&mut self, mut id: usize) -> usize {
        while self.parents[id] != id {
            self.parents[id] = self.parents[self.parents[id]];
            id = self.parents[id];
        }
        id
    }

    fn union(&mut self, left: usize, right: usize) {
        let (left, right) = (self.root(left), self.root(right));
        self.parents[left] = right;
    }
}

struct StaleProbe {
    upper_bound: i64,
    threshold: PruneBefore,
    session_marker: LinePrefilter,
    timestamp_key: Finder<'static>,
    escape: Finder<'static>,
    tail: Vec<u8>,
    escaped_lines: Vec<(usize, usize)>,
    older_lines: Vec<(usize, usize)>,
}

impl StaleProbe {
    fn new(threshold: PruneBefore) -> Self {
        Self {
            threshold,
            upper_bound: i64::MIN,
            session_marker: session_marker(),
            timestamp_key: Finder::new(br#""timestamp""#),
            escape: Finder::new(br"\u00"),
            tail: Vec::new(),
            escaped_lines: Vec::new(),
            older_lines: Vec::new(),
        }
    }

    // NOTE(2026-12-26, #2646): Reader threads reuse probes across files. One large undated tail can leave both the bytes and the line offsets allocated on every reader.
    fn release_grown_buffers(&mut self) {
        if self.tail.capacity() > RETAINED_PROBE_BYTES {
            self.tail.clear();
            self.tail.shrink_to(RETAINED_PROBE_BYTES);
        }
        let line_limit = RETAINED_PROBE_BYTES / std::mem::size_of::<(usize, usize)>();
        for lines in [&mut self.escaped_lines, &mut self.older_lines] {
            if lines.capacity() > line_limit {
                lines.clear();
                lines.shrink_to(line_limit);
            }
        }
    }

    // NOTE(2026-11-21, #2431): On a recent `--since` most files are stale, and each stale file is opened for its tail anyway. Taking the mtime from the open handle saves a path lookup per stale file, and session grouping's first recorded session is read from the same handle rather than from a second open.
    fn file(&mut self, path: &Path, projects_roots: &[PathBuf]) -> (bool, Option<Option<String>>) {
        let Ok((file, metadata)) =
            ccusage_core::state_file::LogFile::open(path).and_then(|file| file.inspect())
        else {
            return (true, None);
        };
        let Some(modified) = modified_millis(&metadata) else {
            return (true, None);
        };
        let len = metadata.len();
        if !self.threshold.is_stale(modified) {
            return (true, None);
        }
        self.upper_bound = modified;
        let in_one_window = len <= TAIL_PROBE_BYTES + 1;
        let recorded_session = if in_one_window {
            None
        } else {
            head_recorded_session_id(&self.session_marker, &file, len)
        };
        // NOTE(2026-11-20, #2376): A restored or imported transcript can keep an mtime older than its records. Pruning on mtime alone silently drops in-window usage, so the latest timestamp in the tail must also be stale.
        let path_session =
            || extract_session_parts(path, containing_projects_root(path, projects_roots)).0;
        let Some(live) = self.tail_reaches(&file, len, &path_session) else {
            return (true, None);
        };
        let recorded_session = if in_one_window {
            Some(lines(&self.tail).find_map(|line| recorded_session_id(&self.session_marker, line)))
        } else {
            recorded_session
        };
        (live, recorded_session)
    }

    // NOTE(2026-11-21, #2431): An undated trailer can follow the last usage. Search backwards in bounded windows and keep a file whose boundary record exceeds the probe budget.
    fn tail_reaches(
        &mut self,
        file: &File,
        len: u64,
        path_session: &dyn Fn() -> String,
    ) -> Option<bool> {
        let mut end = len;
        let mut window = TAIL_PROBE_BYTES + 1;
        loop {
            let mut probe = probe_window(end, window, TAIL_PROBE_BYTES / 2);
            let from = self.read_aligned_tail(file, &mut probe)?;
            match self.judge_records(from, path_session) {
                Records::Reach => return Some(true),
                Records::Older => return Some(false),
                Records::Absent => {}
            }
            end = probe.preceding_end(from);
            if end == 0 {
                return Some(false);
            }
            window = (window * 2).min(PROBE_READ_LIMIT / 2);
        }
    }

    // NOTE(2026-12-24, #2801): An older whole line cannot rule out usage in a record crossing the window edge. Include that one record and exclude earlier complete lines.
    fn read_aligned_tail(&mut self, file: &File, probe: &mut ProbeWindow) -> Option<usize> {
        self.tail.resize(probe.len, 0);
        read_exact_at(file, &mut self.tail, probe.offset).ok()?;
        loop {
            if let Some(newline) = memchr::memrchr(b'\n', &self.tail[..probe.prefix]) {
                return Some(newline + 1);
            }
            if probe.offset == 0 {
                return (probe.len as u64 <= PROBE_READ_LIMIT || self.tail.contains(&b'\n'))
                    .then_some(0);
            }
            let len = probe.len;
            let extra = probe.extend(PROBE_READ_LIMIT + 1)?;
            self.tail.resize(probe.len, 0);
            self.tail.copy_within(..len, extra);
            read_exact_at(file, &mut self.tail[..extra], probe.offset).ok()?;
        }
    }

    // NOTE(2026-11-21, #2431): Parsing every tail line dominated `--since` on logs where most files are stale. Only a `\u006x` or `\u007x` escape can spell a letter of `timestamp`; outside one, every `timestamp` key at any depth is spelled out. So only lines with an escape, or with a spelled value at or after the threshold or one that can't be read off the bytes, need parsing; otherwise the shortest line with a top-level timestamp is enough to call the tail older.
    fn judge_records(&mut self, from: usize, path_session: &dyn Fn() -> String) -> Records {
        let Self {
            threshold,
            upper_bound,
            timestamp_key,
            escape,
            tail,
            escaped_lines,
            older_lines,
            ..
        } = self;
        let window = &tail[from..];
        let mut older = false;
        let mut judge = |line: &[u8]| {
            // NOTE(2026-12-24, #2786): A progress entry has its own timestamp and may be a fork copy. Use the report reader's decision when it recognizes the entry.
            let timestamp = record_timestamp(line);
            let mut reaches = |at: i64| {
                *upper_bound = combined_bound(*upper_bound, at);
                !threshold.is_stale(at)
            };
            let outer = timestamp.map(&mut reaches);
            older |= outer == Some(false);
            crate::daily::usage_reaches(line, reaches, path_session).unwrap_or(outer == Some(true))
        };
        escaped_lines.clear();
        for at in escape.find_iter(window) {
            if escaped_lines.last().is_some_and(|&(_, end)| at < end)
                || !matches!(window.get(at + escape.needle().len()), Some(b'6' | b'7'))
            {
                continue;
            }
            let (start, end) = line_around(window, at);
            escaped_lines.push((start, end));
            if judge(&window[start..end]) {
                return Records::Reach;
            }
        }
        older_lines.clear();
        let mut latest_spelled = i64::MIN;
        let mut escaped = escaped_lines.iter().peekable();
        let mut parsed_through = 0;
        for key in timestamp_key.find_iter(window) {
            while escaped.next_if(|&&(_, end)| end < key).is_some() {}
            if key < parsed_through || escaped.peek().is_some_and(|&&(start, _)| start <= key) {
                continue;
            }
            match spelled_value(&window[key + timestamp_key.needle().len()..]) {
                SpelledValue::NotKey => {}
                SpelledValue::At(timestamp) if threshold.is_stale(timestamp) => {
                    latest_spelled = combined_bound(latest_spelled, timestamp);
                    if older_lines.last().is_none_or(|&(_, end)| end < key) {
                        older_lines.push(line_around(window, key));
                    }
                }
                SpelledValue::At(_) | SpelledValue::Unreadable => {
                    let (start, end) = line_around(window, key);
                    parsed_through = end;
                    if judge(&window[start..end]) {
                        return Records::Reach;
                    }
                }
            }
        }
        // NOTE(2026-12-26): A nested timestamp can overstate this bound. Only a full probe can readmit a file.
        *upper_bound = combined_bound(*upper_bound, latest_spelled);
        if older {
            return Records::Older;
        }
        older_lines.sort_unstable_by_key(|(start, end)| end - start);
        if older_lines.iter().any(|&(start, end)| {
            record_timestamp(&window[start..end]).is_some_and(|at| threshold.is_stale(at))
        }) {
            Records::Older
        } else {
            Records::Absent
        }
    }
}

enum SpelledValue {
    NotKey,
    At(i64),
    Unreadable,
}

fn spelled_value(after_key: &[u8]) -> SpelledValue {
    let Some(value) = after_key.trim_ascii_start().strip_prefix(b":") else {
        return SpelledValue::NotKey;
    };
    value
        .trim_ascii_start()
        .strip_prefix(b"\"")
        .and_then(|value| Some(&value[..memchr::memchr(b'"', value)?]))
        .filter(|value| !value.contains(&b'\\'))
        .and_then(|value| std::str::from_utf8(value).ok())
        .and_then(parse_ts_timestamp)
        .map_or(SpelledValue::Unreadable, |timestamp| {
            SpelledValue::At(timestamp.as_millis())
        })
}

fn line_around(bytes: &[u8], at: usize) -> (usize, usize) {
    let start = memchr::memrchr(b'\n', &bytes[..at]).map_or(0, |newline| newline + 1);
    let end = memchr::memchr(b'\n', &bytes[at..]).map_or(bytes.len(), |newline| at + newline);
    (start, end)
}

fn lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut start = 0;
    memchr::memchr_iter(b'\n', bytes)
        .chain([bytes.len()])
        .map(move |end| {
            let line = &bytes[start..end];
            start = end + 1;
            line
        })
}

enum Records {
    Reach,
    Older,
    Absent,
}

#[cfg(unix)]
fn read_exact_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<()> {
    struct ReadAt<'a> {
        file: &'a File,
        offset: u64,
    }

    impl io::Read for ReadAt<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let read = std::os::unix::fs::FileExt::read_at(self.file, buffer, self.offset)?;
            self.offset += read as u64;
            Ok(read)
        }
    }

    io::Read::read_exact(
        &mut CountedRead::new("io.read.plain_bytes", ReadAt { file, offset }),
        buffer,
    )
}

#[cfg(not(unix))]
fn read_exact_at(mut file: &File, buffer: &mut [u8], offset: u64) -> io::Result<()> {
    io::Seek::seek(&mut file, io::SeekFrom::Start(offset))?;
    io::Read::read_exact(&mut CountedRead::new("io.read.plain_bytes", file), buffer)
}

fn record_timestamp(line: &[u8]) -> Option<i64> {
    #[derive(Deserialize)]
    struct TimestampProbe<'a> {
        #[serde(borrow)]
        timestamp: Option<Text<'a>>,
    }

    serde_json::from_slice::<TimestampProbe<'_>>(line)
        .ok()?
        .timestamp
        .and_then(|timestamp| parse_ts_timestamp(&timestamp.0))
        .map(|timestamp| timestamp.as_millis())
}

fn session_marker() -> LinePrefilter {
    LinePrefilter::all(&[br#""sessionId""#])
}

fn first_recorded_session_id(path: &Path) -> Option<String> {
    let (file, _) = ccusage_core::state_file::LogFile::open(path)
        .ok()?
        .inspect()
        .ok()?;
    recorded_session_id_in(&session_marker(), &file)
}

// NOTE(2026-11-21, #2431): Grouping needs the first recorded session only when some file is live, and a file without one would be read to its end. Read a bounded head here; past that, leave it to the lazy `first_recorded_session_id`.
fn head_recorded_session_id(
    marker: &LinePrefilter,
    file: &File,
    len: u64,
) -> Option<Option<String>> {
    let mut lines = BufReader::new(CountedRead::new(
        "io.read.plain_bytes",
        io::Read::take(file, HEAD_PROBE_BYTES),
    ));
    let mut line = Vec::new();
    while lines.read_until(b'\n', &mut line).ok()? > 0 {
        if let Some(session_id) = recorded_session_id(marker, &line) {
            return Some(Some(session_id));
        }
        line.clear();
    }
    (len <= HEAD_PROBE_BYTES).then_some(None)
}

fn recorded_session_id_in(marker: &LinePrefilter, file: &File) -> Option<String> {
    let mut lines = BufReader::new(CountedRead::new("io.read.plain_bytes", file));
    let mut line = Vec::new();
    while lines.read_until(b'\n', &mut line).ok()? > 0 {
        if let Some(session_id) = recorded_session_id(marker, &line) {
            return Some(session_id);
        }
        line.clear();
    }
    None
}

fn recorded_session_id(marker: &LinePrefilter, line: &[u8]) -> Option<String> {
    #[derive(Deserialize)]
    struct SessionIdProbe {
        #[serde(rename = "sessionId")]
        session_id: Option<String>,
    }

    if !marker.matches(line) {
        return None;
    }
    serde_json::from_slice::<SessionIdProbe>(line)
        .ok()?
        .session_id
}

pub(super) fn modified_millis(metadata: &fs::Metadata) -> Option<i64> {
    metadata
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis()
        .try_into()
        .ok()
}

pub(super) fn is_project_path_segment(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && !value.contains('/')
        && !value.contains('\\')
}

fn below_projects<'a>(path: &'a Path, projects_root: Option<&Path>) -> Option<Vec<&'a str>> {
    let relative = path.strip_prefix(projects_root?).ok()?;
    Some(
        relative
            .components()
            .filter_map(|component| component.as_os_str().to_str())
            .collect(),
    )
}

pub(crate) fn extract_project(path: &Path, projects_root: Option<&Path>) -> String {
    below_projects(path, projects_root)
        .and_then(|parts| parts.first().copied())
        .map_or_else(
            || "unknown".to_string(),
            |part| {
                if part.trim().is_empty() {
                    "unknown"
                } else {
                    part
                }
                .to_string()
            },
        )
}

pub(crate) fn extract_session_parts(path: &Path, projects_root: Option<&Path>) -> (String, String) {
    let Some(relative) = below_projects(path, projects_root) else {
        return ("unknown".to_string(), "Unknown Project".to_string());
    };
    let file_session_id = relative
        .last()
        .and_then(|file_name| file_name.strip_suffix(".jsonl"))
        .filter(|session_id| !session_id.is_empty());
    if relative.len() == 2
        && let Some(session_id) = file_session_id
    {
        return (session_id.to_string(), relative[0].to_string());
    }
    if let Some(subagents_index) = relative
        .iter()
        .enumerate()
        .take(relative.len().saturating_sub(1))
        .skip(2)
        .find_map(|(index, part)| (*part == "subagents").then_some(index))
    {
        let session_id = relative[subagents_index - 1].to_string();
        let project_path = relative[..subagents_index - 1].join(std::path::MAIN_SEPARATOR_STR);
        return (
            session_id,
            if project_path.is_empty() {
                "Unknown Project".to_string()
            } else {
                project_path
            },
        );
    }
    let session_id = relative
        .get(relative.len().saturating_sub(2))
        .copied()
        .unwrap_or("unknown")
        .to_string();
    let project_path = if relative.len() > 2 {
        relative[..relative.len() - 2].join(std::path::MAIN_SEPARATOR_STR)
    } else {
        "Unknown Project".to_string()
    };
    (session_id, project_path)
}

#[cfg(test)]
mod tests;
