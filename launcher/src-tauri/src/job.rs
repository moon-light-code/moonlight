//! A Windows job object that holds `vodka.exe` and every process it starts.
//!
//! The game can relaunch itself (`XLaunchNewGame`: the runtime starts a new
//! `vodka.exe` and the first one ends). Waiting for the first process alone
//! would let the launcher think the game had stopped while the replacement
//! still runs, and unlock profile changes under it. A process started by
//! one in a job joins the same job, so the game counts as running until the
//! job is empty, and Stop ends the replacement too.

use std::process::Child;

pub struct Job {
    #[cfg(windows)]
    handle: windows::Win32::Foundation::HANDLE,
}

// SAFETY: a job handle can be used and closed from any thread.
unsafe impl Send for Job {}

#[cfg(windows)]
impl Job {
    /// A new job holding `child`, or `None` if Windows refuses one (the
    /// launcher then falls back to watching `child` alone).
    pub fn holding(child: &Child) -> Option<Job> {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::{Foundation::HANDLE, System::JobObjects::*};
        use windows::core::PCWSTR;
        // SAFETY: plain Win32 calls on handles we own or that `child` owns.
        unsafe {
            let handle = CreateJobObjectW(None, PCWSTR::null()).ok()?;
            let job = Job { handle };
            AssignProcessToJobObject(job.handle, HANDLE(child.as_raw_handle())).ok()?;
            Some(job)
        }
    }

    /// How many processes in the job are still running.
    pub fn running(&self) -> u32 {
        use windows::Win32::System::JobObjects::*;
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: `info` is the size the class asks for.
        let queried = unsafe {
            QueryInformationJobObject(
                Some(self.handle),
                JobObjectBasicAccountingInformation,
                (&raw mut info).cast(),
                size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                None,
            )
        };
        if queried.is_ok() {
            info.ActiveProcesses
        } else {
            0
        }
    }

    /// Ends every process in the job.
    pub fn terminate(&self) {
        // SAFETY: our own job handle.
        let _ = unsafe { windows::Win32::System::JobObjects::TerminateJobObject(self.handle, 1) };
    }
}

#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        // Closing the handle leaves the processes running.
        // SAFETY: our own handle, closed once.
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(self.handle) };
    }
}

#[cfg(not(windows))]
impl Job {
    pub fn holding(_child: &Child) -> Option<Job> {
        None
    }
    pub fn running(&self) -> u32 {
        0
    }
    pub fn terminate(&self) {}
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    #[test]
    fn processes_a_child_starts_stay_in_the_job() {
        // A shell that starts a second one which outlives it, as the
        // game's relaunch does.
        let mut child = Command::new("cmd")
            .args(["/C", "start", "/B", "ping", "-n", "4", "127.0.0.1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let job = Job::holding(&child).expect("a job");
        child.wait().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(job.running() >= 1, "the started process still counts");
        job.terminate();
        let start = std::time::Instant::now();
        while job.running() > 0 && start.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(job.running(), 0, "Stop ends it too");
    }
}
