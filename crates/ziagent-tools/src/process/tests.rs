#[cfg(windows)]
use std::time::{Duration, Instant};
#[cfg(not(windows))]
use std::time::Duration;

use super::{Launcher, Spawn};

#[cfg(windows)]
fn pid_alive(pid: u32) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let mut code = 0u32;
        let alive = GetExitCodeProcess(handle, &mut code).is_ok() && code == 259;
        let _ = CloseHandle(handle);
        alive
    }
}

#[cfg(windows)]
fn wait_pid_dead(pid: u32) -> bool {
    let deadline = Instant::now() + Duration::from_secs(2);
    while pid_alive(pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    !pid_alive(pid)
}

#[cfg(windows)]
#[test]
fn windows_process_job_timeout_and_drop_reap_children() {
    let proc_t = Launcher::default().spawn("cmd.exe", ["/d", "/c", "ping -n 15 127.0.0.1 >nul"], Spawn::default()).unwrap();
    let pid_t = proc_t.id();
    let started = Instant::now();
    assert_eq!(proc_t.output(Some(Duration::from_millis(120))).err().map(|e| e.kind()), Some(std::io::ErrorKind::TimedOut));
    assert!(started.elapsed() < Duration::from_secs(3) && wait_pid_dead(pid_t));

    let proc_d = Launcher::default().spawn("cmd.exe", ["/d", "/c", "ping -n 15 127.0.0.1 >nul"], Spawn::default()).unwrap();
    let pid_d = proc_d.id();
    assert!(pid_alive(pid_d));
    drop(proc_d);
    assert!(wait_pid_dead(pid_d));
    assert!(super::credential_env("OPENAI_API_KEY".as_ref()) && !super::credential_env("PATH".as_ref()));
}

#[cfg(unix)]
#[test]
fn unix_process_stop_and_timeout_kill() {
    let mut sleeping = Launcher::default().spawn("sleep", ["30"], Spawn::default()).unwrap();
    assert!(!sleeping.stop(Duration::from_secs(5)).unwrap().success());
    let timed = Launcher::default()
        .spawn("sh", ["-c", "while :; do echo x; done"], Spawn::default())
        .unwrap()
        .output(Some(Duration::from_millis(150)));
    assert_eq!(timed.err().map(|e| e.kind()), Some(std::io::ErrorKind::TimedOut));
}
