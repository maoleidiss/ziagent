use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::path::PathBuf;
use std::process::{
    Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Output, Stdio,
};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(windows)]
pub(crate) mod windows;
#[cfg(windows)]
pub use windows::ProcessJob;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Launcher {
    pub prefix: Vec<OsString>,

    pub cwd: Option<PathBuf>,

    pub env: Vec<(OsString, OsString)>,

    pub unset_env: Vec<OsString>,
}

impl Launcher {
    pub fn wrapped(mut self, prefix: impl IntoIterator<Item = impl Into<OsString>>) -> Self {
        self.prefix = prefix.into_iter().map(Into::into).collect();
        self
    }

    pub fn in_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.cwd = Some(dir.into());
        self
    }

    pub fn with_env(mut self, name: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.push((name.into(), value.into()));
        self
    }

    pub fn without_env(mut self, names: impl IntoIterator<Item = impl Into<OsString>>) -> Self {
        self.unset_env.extend(names.into_iter().map(Into::into));
        self
    }

    pub fn command(&self, program: impl AsRef<OsStr>) -> Command {
        let mut command = match self.prefix.split_first() {
            Some((wrapper, arguments)) => {
                let mut command = Command::new(wrapper);
                command.args(arguments).arg(program);
                command
            }
            None => Command::new(program),
        };
        if let Some(dir) = &self.cwd {
            command.current_dir(dir);
        }
        for name in &self.unset_env {
            command.env_remove(name);
        }
        #[cfg(target_os = "macos")]
        if !self.env.iter().any(|(k, _)| k == "PATH")
            && let Some(path) = crate::shell::macos_login_path()
        {
            command.env("PATH", path);
        }
        command.envs(self.env.iter().map(|(name, value)| (name, value)));
        detach(&mut command);
        command
    }

    pub fn spawn(
        &self,
        program: impl AsRef<OsStr>,
        args: impl IntoIterator<Item = impl AsRef<OsStr>>,
        how: Spawn,
    ) -> io::Result<Process> {
        self.spawn_holding(program, args, how, false)
    }

    pub(crate) fn spawn_holding(
        &self,
        program: impl AsRef<OsStr>,
        args: impl IntoIterator<Item = impl AsRef<OsStr>>,
        how: Spawn,
        hold: bool,
    ) -> io::Result<Process> {
        let mut command = self.command(program);
        command.args(args);
        Process::start_holding(command, how, hold)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Spawn {
    pub stdin: Option<Vec<u8>>,

    pub merge_stderr: bool,

    pub grace: Option<Duration>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputLine {
    Out(Vec<u8>),

    Err(Vec<u8>),
}

impl OutputLine {
    pub fn bytes(&self) -> &[u8] {
        match self {
            Self::Out(bytes) | Self::Err(bytes) => bytes,
        }
    }

    pub fn text(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(self.bytes())
    }
}

type Tag = fn(Vec<u8>) -> OutputLine;

const POLL: Duration = Duration::from_millis(10);

const PIPE_GRACE: Duration = Duration::from_millis(100);

pub const STOP_GRACE: Duration = Duration::from_secs(2);

pub const PRIVATE_ENV: [&str; 3] = [
    "ZIAGENT_API_KEY",
    "ZIAGENT_TEST_API_KEY",
    ziagent_core::naming::LEGACY_TEST_API_KEY,
];

/// 仅过滤继承环境中的常见凭据名；不是沙盒，也不承诺识别任意命名的秘密。
pub fn credential_env(name: &OsStr) -> bool {
    let name = name.to_string_lossy().to_ascii_uppercase();
    [
        "API_KEY",
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "CREDENTIALS",
        "ACCESS_KEY_ID",
        "ACCESS_KEY",
        "PAT",
        "PRIVATE_KEY",
        "CONNECTION_STRING",
    ]
    .iter()
    .any(|suffix| name == *suffix || name.ends_with(&format!("_{suffix}")))
        || matches!(
            name.as_str(),
            "AUTHORIZATION" | "GOOGLE_APPLICATION_CREDENTIALS"
        )
}

pub fn inherited_credentials() -> Vec<OsString> {
    std::env::vars_os()
        .map(|(name, _)| name)
        .filter(|name| credential_env(name))
        .collect()
}

const MAX_PIECE: usize = 64 * 1024;

impl Process {
    pub fn start(command: Command, how: Spawn) -> io::Result<Self> {
        Self::start_holding(command, how, false)
    }

    pub(crate) fn start_holding(mut command: Command, how: Spawn, hold: bool) -> io::Result<Self> {
        command.stdin(match how.stdin {
            Some(_) => Stdio::piped(),
            None if hold => Stdio::piped(),
            None => Stdio::null(),
        });
        let mut pipes: Vec<(Box<dyn Read + Send>, Tag)> = Vec::new();
        if how.merge_stderr {
            let (reader, writer) = io::pipe()?;
            command.stdout(writer.try_clone()?).stderr(writer);
            pipes.push((Box::new(reader), OutputLine::Out));
        } else {
            command.stdout(Stdio::piped()).stderr(Stdio::piped());
        }

        let grace = how.grace.map_or(STOP_GRACE, |grace| grace.max(STOP_GRACE));
        let (mut process, sender) = Self::owned(command, grace)?;
        let (stdout, stderr) = (process.take_stdout(), process.take_stderr());
        #[cfg(unix)]
        let (stdout, stderr) = match (stdout, stderr) {
            (Some(stdout), Some(stderr)) => {
                let sender = sender.clone();
                thread::Builder::new()
                    .name("ziagent-process-output".to_owned())
                    .spawn(reading(process.reading.clone(), move || {
                        forward_both(stdout, stderr, &sender);
                    }))?;
                (None, None)
            }
            apart => apart,
        };
        if let Some(stdout) = stdout {
            pipes.push((Box::new(stdout), OutputLine::Out));
        }
        if let Some(stderr) = stderr {
            pipes.push((Box::new(stderr), OutputLine::Err));
        }
        for (pipe, tag) in pipes {
            let sender = sender.clone();
            thread::Builder::new()
                .name("ziagent-process-output".to_owned())
                .spawn(reading(process.reading.clone(), move || {
                    forward(pipe, tag, &sender)
                }))?;
        }
        if let Some(bytes) = how.stdin
            && let Some(mut stdin) = process.take_stdin()
        {
            let (sent, result) = channel();
            thread::Builder::new()
                .name("ziagent-process-input".to_owned())
                .spawn(move || {
                    // 接收方消失表示 Process 已退出；不再有可交付的调用者。
                    let _ = sent.send(write_input(&mut stdin, &bytes));
                })?;
            process.input = Some(result);
        }
        Ok(process)
    }
}

fn write_input(writer: &mut impl io::Write, bytes: &[u8]) -> io::Result<()> {
    writer.write_all(bytes).and_then(|_| writer.flush())
}

fn forward(mut pipe: impl Read, tag: Tag, lines: &Sender<OutputLine>) {
    let mut pending = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        let read = match pipe.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                lines.send(tag(lost(pending, &error))).ok();
                return;
            }
        };
        pending.extend_from_slice(buffer.get(..read).unwrap_or_default());
        let mut start = 0;
        while let Some(end) = pending.get(start..).and_then(piece_end) {
            let piece = pending.get(start..start + end).unwrap_or_default();
            if lines.send(tag(piece.to_vec())).is_err() {
                return;
            }
            start += end;
        }
        pending.drain(..start);
    }
    if !pending.is_empty() {
        lines.send(tag(pending)).ok();
    }
}

#[cfg(unix)]
fn forward_both(
    stdout: std::process::ChildStdout,
    stderr: std::process::ChildStderr,
    lines: &Sender<OutputLine>,
) {
    use std::os::fd::AsRawFd;

    let fds = [stdout.as_raw_fd(), stderr.as_raw_fd()];
    let mut pipes: [(Box<dyn Read>, Tag, Vec<u8>, bool); 2] = [
        (Box::new(stdout), OutputLine::Out, Vec::new(), true),
        (Box::new(stderr), OutputLine::Err, Vec::new(), true),
    ];
    let mut buffer = [0; 8192];
    while pipes.iter().any(|(.., open)| *open) {
        let mut polled = fds.map(|fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        });
        for (poll, (.., open)) in polled.iter_mut().zip(&pipes) {
            if !*open {
                poll.fd = -1;
            }
        }

        let ready = unsafe { libc::poll(polled.as_mut_ptr(), 2, -1) };
        if ready < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            for (_, tag, pending, _) in pipes.iter_mut().filter(|(.., open)| *open) {
                lines.send(tag(lost(std::mem::take(pending), &error))).ok();
            }
            return;
        }
        for (poll, (pipe, tag, pending, open)) in polled.iter().zip(&mut pipes) {
            if !*open || poll.revents == 0 {
                continue;
            }
            let ended = match pipe.read(&mut buffer) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Ok(0) => Some(std::mem::take(pending)),
                Err(error) => Some(lost(std::mem::take(pending), &error)),
                Ok(read) => {
                    pending.extend_from_slice(buffer.get(..read).unwrap_or_default());
                    None
                }
            };
            if let Some(rest) = ended {
                *open = false;
                if !rest.is_empty() && lines.send(tag(rest)).is_err() {
                    return;
                }
                continue;
            }
            let mut start = 0;
            while let Some(end) = pending.get(start..).and_then(piece_end) {
                let piece = pending.get(start..start + end).unwrap_or_default();
                if lines.send(tag(piece.to_vec())).is_err() {
                    return;
                }
                start += end;
            }
            pending.drain(..start);
        }
    }
}

fn lost(mut pending: Vec<u8>, error: &io::Error) -> Vec<u8> {
    if !pending.is_empty() {
        pending.push(b'\n');
    }
    pending
        .extend(format!("ziagent: the rest of this output could not be read: {error}\n").bytes());
    pending
}

fn piece_end(bytes: &[u8]) -> Option<usize> {
    if let Some(at) = bytes.iter().position(|&byte| byte == b'\n') {
        return Some(at + 1);
    }
    let head = bytes.get(..MAX_PIECE)?;
    match std::str::from_utf8(head) {
        Err(error) if error.error_len().is_none() && error.valid_up_to() > 0 => {
            Some(error.valid_up_to())
        }
        _ => Some(head.len()),
    }
}

fn reading(reading: Arc<AtomicUsize>, read: impl FnOnce()) -> impl FnOnce() {
    reading.fetch_add(1, Ordering::SeqCst);
    move || {
        read();
        reading.fetch_sub(1, Ordering::SeqCst);
    }
}

pub struct Process {
    #[cfg(not(windows))]
    child: Child,
    #[cfg(windows)]
    child: windows::Child,
    lines: Receiver<OutputLine>,
    group: Group,

    remote: Option<String>,

    released: bool,

    grace: Duration,

    reading: Arc<AtomicUsize>,
    input: Option<Receiver<io::Result<()>>>,
}

impl Process {
    pub fn start_with_stdio(command: Command) -> io::Result<Self> {
        Self::owned(command, STOP_GRACE).map(|(process, _)| process)
    }

    fn owned(mut command: Command, grace: Duration) -> io::Result<(Self, Sender<OutputLine>)> {
        detach(&mut command);
        let scope = Scope::current();
        let mut calls = scope.as_ref().map(Scope::calls);
        if calls.as_ref().is_some_and(|calls| calls.stopped) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "the call was stopped before the process started",
            ));
        }

        #[cfg(not(windows))]
        let child = {
            #[allow(clippy::disallowed_methods)]
            let spawned = command.spawn();
            drop(command);
            spawned?
        };
        #[cfg(windows)]
        let child = windows::Child::spawn(command)?;
        list(child.id(), grace);
        let group = Group(Arc::new(AtomicU32::new(child.id())));
        if let Some(calls) = &mut calls {
            calls.groups.retain(Group::running);
            calls.groups.push(group.clone());
        }
        let (sender, lines) = channel();
        let process = Self {
            child,
            lines,
            group,
            remote: None,
            released: false,
            grace,
            reading: Arc::default(),
            input: None,
        };
        Ok((process, sender))
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        #[cfg(windows)]
        {
            self.child.take_stdin()
        }
        #[cfg(not(windows))]
        self.child.stdin.take()
    }

    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        #[cfg(windows)]
        {
            self.child.take_stdout()
        }
        #[cfg(not(windows))]
        self.child.stdout.take()
    }

    pub fn take_stderr(&mut self) -> Option<ChildStderr> {
        #[cfg(windows)]
        {
            self.child.take_stderr()
        }
        #[cfg(not(windows))]
        self.child.stderr.take()
    }

    pub fn release(&mut self) {
        self.released = true;
        self.group.0.store(0, Ordering::SeqCst);
        unlist(self.child.id());
    }

    pub fn through(mut self, host: impl Into<String>) -> Self {
        self.remote = Some(host.into());
        self
    }

    pub fn remote(&self) -> Option<&str> {
        self.remote.as_deref()
    }

    pub fn lines(&self) -> &Receiver<OutputLine> {
        &self.lines
    }

    fn finish_input(&mut self) -> io::Result<()> {
        let Some(input) = self.input.take() else {
            return Ok(());
        };
        input
            .recv_timeout(STOP_GRACE)
            .map_err(|e| io::Error::other(format!("stdin write completion unconfirmed: {e}")))?
            .map_err(|e| io::Error::new(e.kind(), format!("stdin write failed: {e}")))
    }

    pub fn group(&self) -> Group {
        self.group.clone()
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let status = self.child.try_wait();
        if !matches!(status, Ok(None)) && self.group.running() {
            self.group.0.store(0, Ordering::SeqCst);
            if !self.released {
                reaped(self.child.id(), false);
            }
        }
        status
    }

    pub fn wait_for(&mut self, timeout: Duration) -> io::Result<Option<ExitStatus>> {
        let deadline = Instant::now().checked_add(timeout);

        let mut nap = Duration::from_millis(1);
        loop {
            if let Some(status) = self.try_wait()? {
                return Ok(Some(status));
            }
            let left = deadline.map_or(POLL, |deadline| {
                deadline.saturating_duration_since(Instant::now())
            });
            if left.is_zero() {
                return Ok(None);
            }
            thread::sleep(left.min(nap));
            nap = (nap * 2).min(POLL);
        }
    }

    pub fn output(mut self, timeout: Option<Duration>) -> io::Result<Output> {
        let deadline = timeout.and_then(|timeout| Instant::now().checked_add(timeout));
        let timed_out = || {
            io::Error::new(
                io::ErrorKind::TimedOut,
                "the process ran past its timeout and was killed",
            )
        };
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());

        loop {
            let left = deadline.map_or(POLL, |deadline| {
                deadline.saturating_duration_since(Instant::now())
            });
            if left.is_zero() {
                self.stop(self.grace).ok();
                return Err(timed_out());
            }
            match self.lines.recv_timeout(left.min(POLL)) {
                Ok(OutputLine::Out(bytes)) => stdout.extend(bytes),
                Ok(OutputLine::Err(bytes)) => stderr.extend(bytes),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        let left = deadline.map_or(Duration::MAX, |deadline| {
            deadline.saturating_duration_since(Instant::now())
        });
        match self.wait_for(left)? {
            Some(status) => {
                self.finish_input()?;
                Ok(Output {
                    status,
                    stdout,
                    stderr,
                })
            }
            None => {
                self.stop(self.grace).ok();
                Err(timed_out())
            }
        }
    }

    pub fn run(
        &mut self,
        deadline: Option<Instant>,
        mut sink: impl FnMut(OutputLine) -> bool,
    ) -> io::Result<Ended> {
        let mut more = true;
        let ended = loop {
            if let Some(status) = self.try_wait()? {
                break Ended::Exited(status);
            }
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                break Ended::TimedOut;
            }
            if !more {
                break Ended::Stopped;
            }
            match self.lines.recv_timeout(POLL) {
                Ok(line) => more = sink(line),
                Err(RecvTimeoutError::Timeout) => {}

                Err(RecvTimeoutError::Disconnected) => {
                    self.wait_for(POLL)?;
                }
            }
        };
        let Ended::Exited(status) = ended else {
            self.stop(self.grace)?;
            if !self.read_rest(&mut drop) {
                return Err(io::Error::other("output pipe drain after stop unconfirmed"));
            }
            return Ok(ended);
        };

        let more = Cell::new(more);
        let mut take = |line| {
            if more.get() {
                more.set(sink(line));
            }
        };
        let held = !self.read_rest(&mut take);

        let left = held && has_members(self.child.id());
        if held || !more.get() {
            self.kill()?;
            if !self.read_rest(&mut take) {
                return Err(io::Error::other("output pipe drain after exit unconfirmed"));
            }
        }
        self.finish_input()?;
        Ok(match (more.get(), left) {
            (false, _) => Ended::Stopped,
            (true, true) => Ended::EndedJobs(status),
            (true, false) => ended,
        })
    }

    fn read_rest(&self, take: &mut impl FnMut(OutputLine)) -> bool {
        let end = Instant::now() + PIPE_GRACE;
        loop {
            let open = self.reading.load(Ordering::SeqCst) > 0;
            let left = end.saturating_duration_since(Instant::now());
            if open && left.is_zero() {
                return false;
            }
            let wait = if open { left.min(POLL) } else { PIPE_GRACE };
            match self.lines.recv_timeout(wait) {
                Ok(line) => take(line),
                Err(RecvTimeoutError::Disconnected) => return true,
                Err(RecvTimeoutError::Timeout) if open => {}
                Err(RecvTimeoutError::Timeout) => return false,
            }
        }
    }

    pub fn stop(&mut self, grace: Duration) -> io::Result<ExitStatus> {
        drop(self.take_stdin());
        #[cfg(unix)]
        if self.try_wait()?.is_none() {
            self.group.terminate();
            self.wait_for(grace)?;
        }
        #[cfg(not(unix))]
        let _ = grace;
        self.kill()
    }

    pub fn kill(&mut self) -> io::Result<ExitStatus> {
        #[cfg(unix)]
        let running = self.group.running();
        self.group.0.store(0, Ordering::SeqCst);
        #[cfg(unix)]
        if running || ledger().listed.contains(&self.child.id()) {
            kill_group_of(self.child.id());
        }
        #[cfg(not(unix))]
        if self.child.try_wait()?.is_none() {
            self.child.kill()?;
        }

        if !self.released {
            reaped(self.child.id(), true);
        }
        self.child.wait()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    Exited(ExitStatus),

    EndedJobs(ExitStatus),

    TimedOut,

    Stopped,
}

impl Drop for Process {
    fn drop(&mut self) {
        if self.group.0.load(Ordering::SeqCst) != 0 {
            self.kill().ok();
        }
    }
}

#[derive(Clone, Debug)]
pub struct Group(Arc<AtomicU32>);

impl Group {
    pub fn kill(&self) {
        self.signal(Signal::Kill);
    }

    pub fn terminate(&self) {
        self.signal(Signal::Terminate);
    }

    pub fn running(&self) -> bool {
        self.leader().is_some()
    }

    fn leader(&self) -> Option<u32> {
        Some(self.0.load(Ordering::SeqCst)).filter(|&id| id != 0)
    }

    fn signal(&self, signal: Signal) {
        let leader = self.0.load(Ordering::SeqCst);
        #[cfg(unix)]
        if leader != 0 {
            signal_group(leader, signal);
        }
        #[cfg(windows)]
        if leader != 0 {
            windows::signal_group(leader);
        }
        #[cfg(not(unix))]
        let _ = (leader, signal);
    }
}

pub struct KillOnDrop(pub Group);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        stop_groups(self.0.leader().into_iter().collect());
    }
}

fn stop_groups(ids: Vec<u32>) {
    if ids.is_empty() {
        return;
    }
    signal_listed(&ids, Signal::Terminate);
    let grace = {
        let mut ledger = ledger();
        ledger.stopping.extend(&ids);
        ledger.grace(&ids)
    };
    let later = ids.clone();
    let spawned = thread::Builder::new()
        .name("ziagent-process-stop".to_owned())
        .spawn(move || {
            thread::sleep(grace);
            killed(&later);
        });
    if spawned.is_err() {
        killed(&ids);
    }
}

fn killed(ids: &[u32]) {
    signal_listed(ids, Signal::Kill);
    let mut ledger = ledger();
    for id in ids {
        ledger.stopping.remove(id);
    }
}

fn signal_listed(ids: &[u32], signal: Signal) {
    let ledger = ledger();
    for id in ids.iter().filter(|id| ledger.listed.contains(id)) {
        #[cfg(unix)]
        signal_group(*id, signal);
        #[cfg(windows)]
        windows::signal_group(*id);
        #[cfg(not(unix))]
        let _ = (id, signal);
    }
}

#[derive(Clone, Copy)]
enum Signal {
    Terminate,
    Kill,
}

#[derive(Clone, Debug, Default)]
pub struct Scope(Arc<Mutex<Calls>>);

#[derive(Debug, Default)]
struct Calls {
    stopped: bool,
    groups: Vec<Group>,
}

thread_local! {

    static CURRENT: RefCell<Option<Scope>> = const { RefCell::new(None) };
}

impl Scope {
    pub fn current() -> Option<Self> {
        CURRENT.with_borrow(Clone::clone)
    }

    pub fn enter<R>(&self, work: impl FnOnce() -> R) -> R {
        struct Back(Option<Scope>);
        impl Drop for Back {
            fn drop(&mut self) {
                CURRENT.set(self.0.take());
            }
        }
        let _back = Back(CURRENT.replace(Some(self.clone())));
        work()
    }

    pub fn is_stopping(&self) -> bool {
        self.calls().stopped
    }

    pub fn stop(&self) {
        let mut calls = self.calls();
        calls.stopped = true;
        let groups = std::mem::take(&mut calls.groups);
        drop(calls);
        stop_groups(groups.iter().filter_map(Group::leader).collect());
    }

    fn calls(&self) -> MutexGuard<'_, Calls> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub const LEDGER_VARIABLE: &str = "ZIAGENT_PROCESS_LEDGER";

const SWEEP: Duration = Duration::from_secs(1);

struct Ledger {
    path: Option<PathBuf>,
    listed: BTreeSet<u32>,
    left: BTreeSet<u32>,

    stopping: BTreeSet<u32>,

    graces: BTreeMap<u32, Duration>,
    sweeping: bool,
}

static LEDGER: Mutex<Ledger> = Mutex::new(Ledger {
    path: None,
    listed: BTreeSet::new(),
    left: BTreeSet::new(),
    stopping: BTreeSet::new(),
    graces: BTreeMap::new(),
    sweeping: false,
});

fn ledger() -> MutexGuard<'static, Ledger> {
    LEDGER.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Ledger {
    fn grace(&self, ids: &[u32]) -> Duration {
        let graces = ids.iter().filter_map(|id| self.graces.get(id)).copied();
        graces.fold(STOP_GRACE, Duration::max)
    }

    fn write(&self) {
        let Some(path) = &self.path else {
            return;
        };
        let text: String = self.listed.iter().map(|id| format!("{id}\n")).collect();
        let written = path.with_extension("tmp");
        std::fs::write(&written, text)
            .and_then(|()| std::fs::rename(&written, path))
            .ok();
    }

    fn keep_left(&mut self, id: u32) {
        self.listed.insert(id);
        self.left.insert(id);
        if !std::mem::replace(&mut self.sweeping, true) {
            let swept = thread::Builder::new()
                .name("ziagent-process-sweep".to_owned())
                .spawn(sweep);
            if swept.is_err() {
                self.sweeping = false;
            }
        }
    }
}

pub fn record_groups(path: impl Into<PathBuf>, adopted: impl IntoIterator<Item = u32>) {
    let mut ledger = ledger();
    ledger.path = Some(path.into());
    for id in adopted.into_iter().filter(|&id| has_members(id)) {
        ledger.keep_left(id);
    }
    ledger.write();
}

pub fn end_left() {
    let ids: Vec<u32> = {
        let ledger = ledger();
        ledger.left.union(&ledger.stopping).copied().collect()
    };
    end(&ids);
}

pub fn end_stopping() {
    let ids: Vec<u32> = ledger().stopping.iter().copied().collect();
    end(&ids);
}

fn end(ids: &[u32]) {
    signal_listed(ids, Signal::Terminate);
    let deadline = Instant::now() + STOP_GRACE;
    while ids.iter().any(|&id| has_members(id)) && Instant::now() < deadline {
        thread::sleep(POLL);
    }
    signal_listed(ids, Signal::Kill);
    for &id in ids {
        unlist(id);
    }
}

fn ledger_path() -> Option<PathBuf> {
    ledger().path.clone()
}

fn list(id: u32, grace: Duration) {
    let mut ledger = ledger();
    ledger.graces.insert(id, grace);
    if ledger.listed.insert(id) {
        ledger.write();
    }
}

fn unlist(id: u32) {
    let mut ledger = ledger();
    ledger.left.remove(&id);
    ledger.stopping.remove(&id);
    ledger.graces.remove(&id);
    if ledger.listed.remove(&id) {
        ledger.write();
    }
}

fn reaped(id: u32, killed: bool) {
    if killed || !has_members(id) {
        unlist(id);
    } else {
        ledger().keep_left(id);
    }
}

fn sweep() {
    loop {
        thread::sleep(SWEEP);
        let mut ledger = ledger();
        let empty: Vec<u32> = ledger
            .left
            .iter()
            .copied()
            .filter(|&id| !has_members(id))
            .collect();
        for id in &empty {
            ledger.left.remove(id);
            ledger.listed.remove(id);
            ledger.stopping.remove(id);
            ledger.graces.remove(id);
        }
        if !empty.is_empty() {
            ledger.write();
        }
        if ledger.left.is_empty() {
            ledger.sweeping = false;
            return;
        }
    }
}

fn has_members(id: u32) -> bool {
    #[cfg(unix)]
    if let Ok(group) = i32::try_from(id) {
        let sent = unsafe { libc::kill(-group, 0) };
        return sent == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
    }
    let _ = id;
    false
}

pub const NON_INTERACTIVE: [(&str, &str); 8] = [
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_EDITOR", NO_EDITOR),
    ("GIT_SEQUENCE_EDITOR", NO_EDITOR),
    ("EDITOR", NO_EDITOR),
    ("VISUAL", NO_EDITOR),
    ("PAGER", "cat"),
    ("GIT_PAGER", "cat"),
    ("GH_PAGER", "cat"),
];

const NO_EDITOR: &str = "false || echo 'no editor here: pass -m or --no-edit' >&2 && false";

pub fn detach(command: &mut Command) {
    let set: BTreeSet<OsString> = command
        .get_envs()
        .map(|(name, _)| name.to_os_string())
        .collect();
    for (name, value) in NON_INTERACTIVE {
        if !set.contains(OsStr::new(name)) {
            command.env(name, value);
        }
    }
    if let Some(ledger) = ledger_path() {
        command.env(LEDGER_VARIABLE, ledger);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;

        unsafe {
            command.pre_exec(|| {
                if libc::getsid(0) == libc::getpid() || libc::setsid() != -1 {
                    Ok(())
                } else {
                    Err(std::io::Error::last_os_error())
                }
            });
        }
    }
}

pub fn foreground(command: &mut Command) -> io::Result<ExitStatus> {
    #[allow(clippy::disallowed_methods)]
    command.status()
}

#[cfg(unix)]
pub fn kill_group(child: &mut Child) {
    kill_group_of(child.id());
}

#[cfg(unix)]
pub fn kill_group_of(leader: u32) {
    signal_group(leader, Signal::Kill);
}

#[cfg(unix)]
fn signal_group(leader: u32, signal: Signal) {
    let signal = match signal {
        Signal::Terminate => libc::SIGTERM,
        Signal::Kill => libc::SIGKILL,
    };
    if let Ok(group) = i32::try_from(leader) {
        unsafe {
            libc::kill(-group, signal);
        }
    }
}

#[cfg(not(unix))]
pub fn kill_group(child: &mut Child) {
    child.kill().ok();
}

#[cfg(test)]
mod tests;
