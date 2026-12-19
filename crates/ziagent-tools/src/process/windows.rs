use std::collections::HashMap;
use std::io;
use std::process::{ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, Weak};

use process_wrap::std::{ChildWrapper, CommandWrap, CreationFlags, JobObject};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

type Wrapped = Mutex<Box<dyn ChildWrapper>>;
static CHILDREN: LazyLock<Mutex<HashMap<u32, Weak<Wrapped>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(super) struct Child {
    id: u32,
    wrapped: Arc<Wrapped>,
    job_object: Option<ProcessJob>,
}

impl Child {
    pub(super) fn spawn(command: Command) -> io::Result<Self> {
        // 依赖库先挂起子进程、加入 Job 再恢复，避免子进程抢先脱离管理。
        let wrapped = CommandWrap::from(command)
            .wrap(CreationFlags(CREATE_NO_WINDOW))
            .wrap(JobObject)
            .spawn()?;
        let id = wrapped.id();
        let job_object = ProcessJob::attach_pid(id).ok();
        let wrapped = Arc::new(Mutex::new(wrapped));
        lock(&CHILDREN).insert(id, Arc::downgrade(&wrapped));
        Ok(Self {
            id,
            wrapped,
            job_object,
        })
    }

    pub(super) fn id(&self) -> u32 {
        self.id
    }

    pub(super) fn take_stdin(&self) -> Option<ChildStdin> {
        lock(&self.wrapped).stdin().take()
    }

    pub(super) fn take_stdout(&self) -> Option<ChildStdout> {
        lock(&self.wrapped).stdout().take()
    }

    pub(super) fn take_stderr(&self) -> Option<ChildStderr> {
        lock(&self.wrapped).stderr().take()
    }

    pub(super) fn try_wait(&self) -> io::Result<Option<ExitStatus>> {
        let mut child = lock(&self.wrapped);
        let status = child.try_wait()?;
        if status.is_some() {
            // 本批 Shell 只允许一次调用拥有的前台作业；根进程结束时回收整个作业树后代。
            if let Some(jo) = &self.job_object {
                let _ = jo.terminate();
            }
            let _ = child.start_kill();
        }
        Ok(status)
    }

    pub(super) fn kill(&self) -> io::Result<()> {
        if let Some(jo) = &self.job_object {
            let _ = jo.terminate();
        }
        lock(&self.wrapped).start_kill()
    }

    pub(super) fn wait(&self) -> io::Result<ExitStatus> {
        lock(&self.wrapped).wait()
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        lock(&CHILDREN).remove(&self.id);
        if let Some(jo) = &self.job_object {
            let _ = jo.terminate();
        }
        let _ = lock(&self.wrapped).start_kill();
    }
}

pub(super) fn signal_group(id: u32) {
    let child = lock(&CHILDREN).get(&id).and_then(Weak::upgrade);
    if let Some(child) = child {
        let _ = lock(&child).start_kill();
    }
}

pub struct ProcessJob(windows::Win32::Foundation::HANDLE);

unsafe impl Send for ProcessJob {}
unsafe impl Sync for ProcessJob {}

impl ProcessJob {
    pub fn attach_pid(pid: u32) -> io::Result<Self> {
        use windows::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };
        use windows::Win32::System::Threading::{
            OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
        };

        unsafe {
            let proc = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid)
                .map_err(|e| io::Error::other(format!("OpenProcess({pid}) failed: {e}")))?;
            let job = CreateJobObjectW(None, None)
                .map_err(|e| {
                    let _ = CloseHandle(proc);
                    io::Error::other(format!("CreateJobObjectW failed: {e}"))
                })?;
            if job.is_invalid() || job == INVALID_HANDLE_VALUE {
                let _ = CloseHandle(proc);
                return Err(io::Error::last_os_error());
            }
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if let Err(err) = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) {
                let _ = CloseHandle(job);
                let _ = CloseHandle(proc);
                return Err(io::Error::other(format!("SetInformationJobObject failed: {err}")));
            }
            if let Err(err) = AssignProcessToJobObject(job, proc) {
                let _ = CloseHandle(proc);
                let _ = CloseHandle(job);
                return Err(io::Error::other(format!("AssignProcessToJobObject failed: {err}")));
            }
            let _ = CloseHandle(proc);
            Ok(Self(job))
        }
    }

    pub fn terminate(&self) -> io::Result<()> {
        use windows::Win32::System::JobObjects::TerminateJobObject;
        unsafe { TerminateJobObject(self.0, 1) }
            .map_err(|e| io::Error::other(format!("TerminateJobObject failed: {e}")))
    }
}

impl Drop for ProcessJob {
    fn drop(&mut self) {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::JobObjects::TerminateJobObject;
        unsafe {
            let _ = TerminateJobObject(self.0, 1);
            let _ = CloseHandle(self.0);
        }
    }
}
