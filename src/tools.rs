//! Paths to the external programs, and a process runner with a timeout.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub struct Tools {
    /// `build/abi-fuzz`, holding everything that setup produced.
    pub root: PathBuf,
    /// This crate's source directory.
    pub src: PathBuf,
    pub rustc: PathBuf,
    /// `librustc_driver.so`, which is where all the code is.
    pub driver: PathBuf,
    pub clang: PathBuf,
    pub lld: PathBuf,
    pub bfd: PathBuf,
    pub qemu: PathBuf,
    pub llvm_bin: PathBuf,
}

impl Tools {
    pub fn new(root: &Path) -> Result<Tools, String> {
        let root = root.canonicalize().map_err(|e| format!("{}: {e}", root.display()))?;
        let env = |k: &str, d: PathBuf| std::env::var_os(k).map_or(d, PathBuf::from);
        let llvm_bin = env("ABIFUZZ_LLVM_BIN", root.join("llvm/bin"));
        let rustc =
            env("ABIFUZZ_RUSTC", root.join("rust/x86_64-unknown-linux-gnu/stage1/bin/rustc"));
        let t = Tools {
            src: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            driver: find_driver(&rustc)?,
            rustc,
            clang: env("ABIFUZZ_CLANG", llvm_bin.join("clang")),
            lld: llvm_bin.join("lld"),
            bfd: root.join("binutils/ld/ld-new"),
            qemu: env("ABIFUZZ_QEMU", root.join("pkgs/qemu/usr/bin")),
            llvm_bin,
            root,
        };
        for p in [&t.rustc, &t.clang, &t.lld] {
            if !p.exists() {
                return Err(format!("{} not found; run scripts/setup.sh first", p.display()));
            }
        }
        Ok(t)
    }

    pub fn target_dir(&self, name: &str) -> PathBuf {
        self.root.join("targets").join(name)
    }
}

fn find_driver(rustc: &Path) -> Result<PathBuf, String> {
    let missing = || format!("no compiler at {}; run scripts/setup.sh first", rustc.display());
    let lib = rustc.parent().and_then(Path::parent).ok_or_else(missing)?.join("lib");
    let mut files = std::fs::read_dir(&lib).map_err(|_| missing())?.flatten().map(|e| e.path());
    let is_driver = |p: &PathBuf| {
        let n = p.file_name().unwrap().to_string_lossy();
        n.starts_with("librustc_driver") && n.ends_with(".so")
    };
    files.find(is_driver).ok_or_else(missing)
}

#[derive(Debug)]
pub struct Output {
    /// Exit code, or `None` if killed by a signal or timed out.
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub timed_out: bool,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.code == Some(0)
    }
}

/// Run a command, capturing output through files in `dir` so that no reader threads are needed.
pub fn run(cmd: &mut Command, dir: &Path, tag: &str, timeout: Duration) -> Output {
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    let (op, ep) = (dir.join(format!("{tag}.out")), dir.join(format!("{tag}.err")));
    cmd.stdin(Stdio::null())
        .stdout(File::create(&op).expect("create stdout file"))
        .stderr(File::create(&ep).expect("create stderr file"))
        // Its own process group, so that a timeout can take down children as well.
        .process_group(0);
    // An executable this process has just written can be "busy": another thread may have forked
    // while the file was open for writing, and its child holds a copy of the descriptor until it
    // calls exec. That resolves itself within moments.
    let mut tries = 0;
    let mut child = loop {
        match cmd.spawn() {
            Ok(c) => break c,
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && tries < 1000 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(e) => panic!("spawn {:?}: {e}", cmd.get_program()),
        }
    };
    let start = Instant::now();
    let mut nap = Duration::from_micros(200);
    let (status, timed_out) = loop {
        if let Some(s) = child.try_wait().expect("wait") {
            break (s, false);
        }
        if start.elapsed() > timeout {
            unsafe { kill(-(child.id() as i32), 9) };
            break (child.wait().expect("wait"), true);
        }
        std::thread::sleep(nap);
        nap = (nap * 5 / 4).min(Duration::from_millis(10));
    };
    let stderr = std::fs::read(&ep).unwrap_or_default();
    Output {
        code: status.code(),
        signal: status.signal(),
        timed_out,
        stdout: std::fs::read(&op).unwrap_or_default(),
        // If there is too much of it, do not leave half a line at the end.
        stderr: String::from_utf8_lossy(match stderr.get(..200_000) {
            Some(s) => &s[..s.iter().rposition(|b| *b == b'\n').unwrap_or(s.len())],
            None => &stderr,
        })
        .into_owned(),
    }
}

/// Crashing is a normal thing for test programs to do. Without this, every crash leaves a file of
/// several megabytes behind (qemu), or keeps the system's core dump handler busy for seconds.
///
/// The limit is inherited by child processes. It is 1 rather than 0 because the kernel ignores 0 if
/// `core_pattern` is a pipe, whereas 1 is documented to mean "no dump" there; see core(5).
pub fn disable_core_dumps() {
    const RLIMIT_CORE: i32 = 4;
    let r = unsafe { setrlimit(RLIMIT_CORE, &[1, 1]) };
    assert_eq!(r, 0, "setrlimit: {}", std::io::Error::last_os_error());
}

unsafe extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
    fn setrlimit(resource: i32, limit: &[u64; 2]) -> i32;
}
