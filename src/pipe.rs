#[cfg(windows)]
mod imp {
    use std::ffi::OsStr;
    use std::io::{Read, Write};
    use std::os::windows::ffi::OsStrExt;
    use std::process::{Command, Stdio};
    use std::ptr::null;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    };
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_IO_PENDING,
        ERROR_NO_DATA, ERROR_OPERATION_ABORTED, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE,
        WAIT_OBJECT_0,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
        PIPE_ACCESS_DUPLEX,
    };
    use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
        PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    use windows_sys::Win32::System::Threading::{
        CreateEventW, SetEvent, WaitForMultipleObjects, INFINITE,
    };

    pub const DOCKER_PIPE_NAME: &str = r"\\.\pipe\docker_engine";
    const BUF_SIZE: usize = 64 * 1024;

    struct OwnedHandle(HANDLE);
    unsafe impl Send for OwnedHandle {}
    unsafe impl Sync for OwnedHandle {}
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    pub struct PipeServer {
        stop_flag: Arc<AtomicBool>,
        stop_event: Arc<OwnedHandle>,
    }

    impl PipeServer {
        pub fn start<F>(pipe_name: &str, spawn_backend: F) -> Self
        where
            F: Fn() -> Option<Command> + Send + Sync + 'static,
        {
            let stop_flag = Arc::new(AtomicBool::new(false));
            let stop_event = Arc::new(OwnedHandle(unsafe { CreateEventW(null(), 1, 0, null()) }));
            let flag = stop_flag.clone();
            let ev = stop_event.clone();
            let name = pipe_name.to_string();
            let backend = Arc::new(spawn_backend);

            std::thread::spawn(move || accept_loop(&name, flag, ev, backend));
            Self { stop_flag, stop_event }
        }

        pub fn stop(&self) {
            self.stop_flag.store(true, Ordering::SeqCst);
            unsafe { SetEvent(self.stop_event.0) };
        }
    }

    impl Drop for PipeServer {
        fn drop(&mut self) {
            self.stop();
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    fn create_pipe(name_w: &[u16], first: bool) -> Result<OwnedHandle, u32> {
        let mut open_mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
        if first {
            open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }
        let pipe_mode =
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
        let h = unsafe {
            CreateNamedPipeW(
                name_w.as_ptr(),
                open_mode,
                pipe_mode,
                PIPE_UNLIMITED_INSTANCES,
                BUF_SIZE as u32,
                BUF_SIZE as u32,
                0,
                null(),
            )
        };
        if h == INVALID_HANDLE_VALUE || h.is_null() {
            Err(unsafe { GetLastError() })
        } else {
            Ok(OwnedHandle(h))
        }
    }

    fn wait_for_client(pipe: HANDLE, stop_event: HANDLE) -> Result<bool, u32> {
        let connect_ev = OwnedHandle(unsafe { CreateEventW(null(), 1, 0, null()) });
        let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
        ov.hEvent = connect_ev.0;

        let ok = unsafe { ConnectNamedPipe(pipe, &mut ov) };
        if ok != 0 {
            return Ok(true);
        }
        match unsafe { GetLastError() } {
            ERROR_PIPE_CONNECTED => Ok(true),
            ERROR_IO_PENDING => {
                let handles = [connect_ev.0, stop_event];
                let wait = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
                if wait == WAIT_OBJECT_0 {
                    let mut transferred = 0u32;
                    let res = unsafe { GetOverlappedResult(pipe, &ov, &mut transferred, 1) };
                    Ok(res != 0)
                } else {
                    unsafe { CancelIoEx(pipe, &ov) };
                    let mut transferred = 0u32;
                    unsafe { GetOverlappedResult(pipe, &ov, &mut transferred, 1) };
                    Ok(false)
                }
            }
            err => Err(err),
        }
    }

    fn accept_loop<F>(
        pipe_name: &str,
        stop_flag: Arc<AtomicBool>,
        stop_event: Arc<OwnedHandle>,
        backend: Arc<F>,
    ) where
        F: Fn() -> Option<Command> + Send + Sync + 'static,
    {
        let name_w = wide(pipe_name);
        let mut owned_pipe = false;
        while !stop_flag.load(Ordering::SeqCst) {
            let pipe = match create_pipe(&name_w, !owned_pipe) {
                Ok(p) => {
                    owned_pipe = true;
                    p
                }
                Err(ERROR_ACCESS_DENIED) if !owned_pipe => {
                    // Another daemon (e.g. Docker Desktop or Podman) owns the pipe; wait quietly.
                    let handles = [stop_event.0];
                    unsafe { WaitForMultipleObjects(1, handles.as_ptr(), 0, 5_000) };
                    continue;
                }
                Err(_) => {
                    let handles = [stop_event.0];
                    unsafe { WaitForMultipleObjects(1, handles.as_ptr(), 0, 1_000) };
                    continue;
                }
            };

            match wait_for_client(pipe.0, stop_event.0) {
                Ok(true) if !stop_flag.load(Ordering::SeqCst) => {
                    let backend = backend.clone();
                    std::thread::spawn(move || serve_connection(pipe, &*backend));
                }
                _ => break,
            }
        }
    }

    fn read_overlapped(pipe: HANDLE, ev: HANDLE, buf: &mut [u8]) -> Result<usize, u32> {
        let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
        ov.hEvent = ev;
        let mut n = 0u32;
        let ok = unsafe {
            ReadFile(pipe, buf.as_mut_ptr(), buf.len() as u32, &mut n, &mut ov)
        };
        if ok != 0 {
            return Ok(n as usize);
        }
        match unsafe { GetLastError() } {
            ERROR_IO_PENDING => {
                if unsafe { GetOverlappedResult(pipe, &ov, &mut n, 1) } != 0 {
                    Ok(n as usize)
                } else {
                    match unsafe { GetLastError() } {
                        ERROR_BROKEN_PIPE | ERROR_NO_DATA | ERROR_OPERATION_ABORTED => Ok(0),
                        e => Err(e),
                    }
                }
            }
            ERROR_BROKEN_PIPE | ERROR_NO_DATA | ERROR_OPERATION_ABORTED => Ok(0),
            e => Err(e),
        }
    }

    fn write_all_overlapped(pipe: HANDLE, ev: HANDLE, mut data: &[u8]) -> Result<(), u32> {
        while !data.is_empty() {
            let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
            ov.hEvent = ev;
            let mut n = 0u32;
            let ok = unsafe {
                WriteFile(pipe, data.as_ptr(), data.len() as u32, &mut n, &mut ov)
            };
            let written = if ok != 0 {
                n as usize
            } else if unsafe { GetLastError() } == ERROR_IO_PENDING {
                if unsafe { GetOverlappedResult(pipe, &ov, &mut n, 1) } != 0 {
                    n as usize
                } else {
                    return Err(unsafe { GetLastError() });
                }
            } else {
                return Err(unsafe { GetLastError() });
            };
            if written == 0 {
                return Err(ERROR_BROKEN_PIPE);
            }
            data = &data[written..];
        }
        Ok(())
    }

    fn serve_connection<F>(pipe: OwnedHandle, spawn_backend: &F)
    where
        F: Fn() -> Option<Command>,
    {
        let Some(mut cmd) = spawn_backend() else { return };
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        let Ok(mut child) = cmd.spawn() else { return };
        let Some(mut child_in) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return;
        };
        let Some(mut child_out) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return;
        };

        let pipe_raw = pipe.0 as usize;
        let child_ref = Mutex::new(child);
        let backend_done = AtomicBool::new(false);

        std::thread::scope(|s| {
            let reader = s.spawn(|| {
                let ev = OwnedHandle(unsafe { CreateEventW(null(), 1, 0, null()) });
                let mut buf = vec![0u8; BUF_SIZE];
                loop {
                    match read_overlapped(pipe_raw as HANDLE, ev.0, &mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if child_in.write_all(&buf[..n]).is_err() {
                                break;
                            }
                        }
                    }
                }
                drop(child_in);
                // Windows named pipes have no half-close: if the client closed first, stop streaming backends cleanly.
                if !backend_done.load(Ordering::SeqCst) {
                    if let Ok(mut c) = child_ref.lock() {
                        let _ = c.kill();
                    }
                }
            });

            let ev = OwnedHandle(unsafe { CreateEventW(null(), 1, 0, null()) });
            let mut buf = vec![0u8; BUF_SIZE];
            loop {
                match child_out.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if write_all_overlapped(pipe_raw as HANDLE, ev.0, &buf[..n]).is_err() {
                            break;
                        }
                    }
                }
            }
            backend_done.store(true, Ordering::SeqCst);
            unsafe { CancelIoEx(pipe_raw as HANDLE, null()) };
            let _ = reader.join();
        });

        if let Ok(mut c) = child_ref.into_inner() {
            let _ = c.wait();
        }
    }

    /// Start the `\\.\pipe\docker_engine` forwarder for `docklet-machine`.
    pub fn start_docker_pipe(engine: Arc<crate::Engine>) -> PipeServer {
        // ponytail: spawns `wsl -d docklet-machine -e docker system dial-stdio` per connection (~30ms); switch to a persistent vsock/AF_UNIX mux if sub-millisecond RPC is ever needed.
        PipeServer::start(DOCKER_PIPE_NAME, move || {
            if engine.stopping.load(Ordering::SeqCst) {
                return None;
            }
            Some(crate::wsl(crate::DISTRO, false, &["docker", "system", "dial-stdio"]))
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::fs::OpenOptions;
        use std::time::Duration;

        #[test]
        fn named_pipe_forwards_full_duplex_and_stops_cleanly() {
            let pipe_name = format!(r"\\.\pipe\docklet-test-{}", std::process::id());
            let server = PipeServer::start(&pipe_name, || {
                let mut cmd = Command::new("powershell.exe");
                cmd.args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "$line = [Console]::In.ReadLine(); [Console]::Out.Write('ECHO:' + $line)",
                ]);
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x08000000);
                Some(cmd)
            });

            // Wait briefly for the accept thread to create the pipe instance.
            let mut client = None;
            for _ in 0..40 {
                if let Ok(f) = OpenOptions::new().read(true).write(true).open(&pipe_name) {
                    client = Some(f);
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            let mut client = client.expect("failed to connect to test named pipe");
            client.write_all(b"ping-docklet\n").unwrap();
            client.flush().unwrap();

            let mut resp = String::new();
            client.read_to_string(&mut resp).unwrap();
            assert_eq!(resp, "ECHO:ping-docklet");

            // While server is active, creating another first-instance pipe with the same name must be denied.
            assert_eq!(create_pipe(&wide(&pipe_name), true).err(), Some(ERROR_ACCESS_DENIED));

            server.stop();
        }
    }
}

#[cfg(windows)]
pub use imp::{start_docker_pipe, PipeServer};
