//! Start a review window without giving it any of the caller's pipe or file handles.
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::ExitStatusExt;
use std::path::Path;
use std::process::ExitStatus;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, GetExitCodeProcess, INFINITE, PROCESS_INFORMATION, STARTUPINFOW,
    TerminateProcess, WaitForSingleObject,
};

pub(super) struct ReviewProcess {
    handle: OwnedHandle,
    id: u32,
}

pub(super) fn spawn(gui: &Path, preview_id: &str, window_id: &str) -> io::Result<ReviewProcess> {
    let executable = gui.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    // lpApplicationName selects the absolute executable. Both argument values are validated UUIDs.
    let mut args =
        format!("remoteroom-publish-desktop --preview-id {preview_id} --window-id {window_id}")
            .encode_utf16()
            .chain([0])
            .collect::<Vec<_>>();
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    // Rust's Command on stable Windows enables handle inheritance, even with null stdio.
    // A surviving WebView2 child would then keep a render hook's stdout pipe open.
    let created = unsafe {
        CreateProcessW(
            executable.as_ptr(),
            args.as_mut_ptr(),
            null(),
            null(),
            0,
            0,
            null(),
            null(),
            &startup,
            &mut process,
        )
    };
    if created == 0 {
        return Err(io::Error::last_os_error());
    }
    // A successful CreateProcessW transfers ownership of both handles to this caller.
    let handle = unsafe { OwnedHandle::from_raw_handle(process.hProcess) };
    drop(unsafe { OwnedHandle::from_raw_handle(process.hThread) });
    Ok(ReviewProcess {
        handle,
        id: process.dwProcessId,
    })
}

impl ReviewProcess {
    pub(super) fn id(&self) -> u32 {
        self.id
    }

    pub(super) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        match unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) } {
            WAIT_TIMEOUT => Ok(None),
            WAIT_OBJECT_0 => {
                let mut code = 0;
                if unsafe { GetExitCodeProcess(self.handle.as_raw_handle(), &mut code) } == 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(Some(ExitStatus::from_raw(code)))
            }
            _ => Err(io::Error::last_os_error()),
        }
    }

    pub(super) fn kill(&mut self) -> io::Result<()> {
        if unsafe { TerminateProcess(self.handle.as_raw_handle(), 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn wait(&mut self) -> io::Result<()> {
        match unsafe { WaitForSingleObject(self.handle.as_raw_handle(), INFINITE) } {
            WAIT_OBJECT_0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        }
    }
}
