//! Raw byte transport to printers: system spooler, TCP (port 9100) and device paths.

use std::io::Write;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::DeviceError;

/// The default raw print port (JetDirect / AppSocket).
pub const DEFAULT_RAW_PORT: u16 = 9100;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const WRITE_TIMEOUT: Duration = Duration::from_secs(15);

/// Where to send raw printer bytes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PrinterTarget {
    /// A printer queue name of the operating system.
    System(String),
    /// A network printer as "host:port". The port is 9100 when not given.
    Tcp(String),
    /// A serial port, a device file or a plain file ("COM3", "/dev/usb/lp0").
    Path(String),
}

impl Default for PrinterTarget {
    fn default() -> Self {
        PrinterTarget::System(String::new())
    }
}

/// Sends raw bytes to a printer. The bytes go to the printer without change.
pub fn send_raw(target: &PrinterTarget, bytes: &[u8]) -> Result<(), DeviceError> {
    match target {
        PrinterTarget::System(name) => {
            let name = name.trim();
            if name.is_empty() {
                return Err(DeviceError::InvalidTarget("empty printer name".into()));
            }
            system::send(name, bytes)
        }
        PrinterTarget::Tcp(addr) => send_tcp(addr, bytes),
        PrinterTarget::Path(path) => send_path(path, bytes),
    }
}

/// Returns the names of the printer queues of the operating system.
/// Returns an empty list when the list is not available.
pub fn list_system_printers() -> Vec<String> {
    system::list()
}

/// Adds the default port to an address without a port.
pub(crate) fn normalize_tcp_addr(addr: &str) -> Result<String, DeviceError> {
    let a = addr.trim();
    if a.is_empty() {
        return Err(DeviceError::InvalidTarget("empty network address".into()));
    }
    if let Some(rest) = a.strip_prefix('[') {
        // "[v6]" or "[v6]:port".
        return match rest.find(']') {
            Some(end) if rest[end + 1..].is_empty() => Ok(format!("{a}:{DEFAULT_RAW_PORT}")),
            Some(end) if rest[end + 1..].starts_with(':') => Ok(a.to_string()),
            _ => Err(DeviceError::InvalidTarget(a.to_string())),
        };
    }
    match a.matches(':').count() {
        0 => Ok(format!("{a}:{DEFAULT_RAW_PORT}")),
        1 => Ok(a.to_string()),
        // A bare IPv6 address.
        _ => Ok(format!("[{a}]:{DEFAULT_RAW_PORT}")),
    }
}

fn send_tcp(addr: &str, bytes: &[u8]) -> Result<(), DeviceError> {
    let full = normalize_tcp_addr(addr)?;
    let addrs: Vec<SocketAddr> = full
        .to_socket_addrs()
        .map_err(|e| DeviceError::InvalidTarget(format!("{full}: {e}")))?
        .collect();
    if addrs.is_empty() {
        return Err(DeviceError::InvalidTarget(full));
    }
    let mut last_err: Option<std::io::Error> = None;
    for sa in &addrs {
        match TcpStream::connect_timeout(sa, CONNECT_TIMEOUT) {
            Ok(mut stream) => {
                stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
                stream.set_nodelay(true)?;
                stream.write_all(bytes)?;
                stream.flush()?;
                // Tell the printer that the job is complete. Some printers
                // close first, so an error here is not a print failure.
                let _ = stream.shutdown(std::net::Shutdown::Write);
                return Ok(());
            }
            Err(e) => last_err = Some(e),
        }
    }
    match last_err {
        Some(e) if e.kind() == std::io::ErrorKind::TimedOut => {
            Err(DeviceError::Timeout(format!("connect to {full}")))
        }
        Some(e) => Err(DeviceError::Io(e)),
        None => Err(DeviceError::InvalidTarget(full)),
    }
}

fn device_path(path: &str) -> PathBuf {
    let p = path.trim();
    if cfg!(windows) {
        let upper = p.to_ascii_uppercase();
        let is_port = ["COM", "LPT"].iter().any(|prefix| {
            upper
                .strip_prefix(prefix)
                .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        });
        if is_port {
            return PathBuf::from(format!(r"\\.\{upper}"));
        }
    }
    PathBuf::from(p)
}

fn send_path(path: &str, bytes: &[u8]) -> Result<(), DeviceError> {
    if path.trim().is_empty() {
        return Err(DeviceError::InvalidTarget("empty path".into()));
    }
    let p = device_path(path);
    // Replace the content of a regular file. Do not truncate a device.
    let regular = std::fs::metadata(&p).map(|m| m.is_file()).unwrap_or(true);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(regular)
        .truncate(regular)
        .open(&p)?;
    file.write_all(bytes)?;
    file.flush()?;
    Ok(())
}

/// Writes the HTML to a temporary file and opens it in the default browser.
///
/// The function adds a script that opens the print dialog when the page loads.
pub fn open_html_for_print(html: &str) -> Result<(), DeviceError> {
    let script = "<script>window.addEventListener('load',function(){window.print();});</script>";
    let page = match html.rfind("</body>") {
        Some(pos) => format!("{}{script}{}", &html[..pos], &html[pos..]),
        None => format!("{html}{script}"),
    };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let path =
        std::env::temp_dir().join(format!("rasidu-print-{}-{stamp}.html", std::process::id()));
    std::fs::write(&path, page)?;
    open_in_browser(&path)
}

fn open_in_browser(path: &std::path::Path) -> Result<(), DeviceError> {
    let mut cmd = if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        // The empty string is the window title for "start".
        c.arg("/C").arg("start").arg("").arg(path);
        c
    } else if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("open");
        c.arg(path);
        c
    } else {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(path);
        c
    };
    let status = cmd
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(DeviceError::Command(format!(
            "browser open failed with {status}"
        )))
    }
}

#[cfg(not(windows))]
mod system {
    use std::io::Write;
    use std::process::{Command, Stdio};

    use crate::error::DeviceError;

    pub fn send(name: &str, bytes: &[u8]) -> Result<(), DeviceError> {
        if name.starts_with('-') {
            return Err(DeviceError::InvalidTarget(name.to_string()));
        }
        let mut child = Command::new("lp")
            .args(["-d", name, "-o", "raw", "-s"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        let write_result = match child.stdin.take() {
            Some(mut stdin) => stdin.write_all(bytes).and_then(|_| stdin.flush()),
            None => Ok(()),
        };
        // Always wait for the child so that no zombie process stays.
        let output = child.wait_with_output()?;
        write_result?;
        if output.status.success() {
            Ok(())
        } else {
            let msg = String::from_utf8_lossy(&output.stderr).trim().to_string();
            if msg.to_ascii_lowercase().contains("does not exist") {
                Err(DeviceError::PrinterNotFound(name.to_string()))
            } else {
                Err(DeviceError::Command(format!("lp: {msg}")))
            }
        }
    }

    fn run_lpstat(arg: &str) -> Option<String> {
        let out = Command::new("lpstat")
            .arg(arg)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if out.status.success() {
            Some(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            None
        }
    }

    pub fn list() -> Vec<String> {
        if let Some(text) = run_lpstat("-e") {
            return text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect();
        }
        // Old CUPS versions do not know "-e". "lpstat -a" starts each line
        // with the queue name.
        run_lpstat("-a")
            .map(|text| {
                text.lines()
                    .filter_map(|l| l.split_whitespace().next())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[cfg(windows)]
mod system {
    //! Raw printing through the Windows print spooler.

    use std::ffi::c_void;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::{GetLastError, ERROR_INSUFFICIENT_BUFFER, HANDLE};
    use windows_sys::Win32::Graphics::Printing::{
        ClosePrinter, EndDocPrinter, EndPagePrinter, EnumPrintersW, OpenPrinterW, StartDocPrinterW,
        StartPagePrinter, WritePrinter, DOC_INFO_1W, PRINTER_ENUM_CONNECTIONS, PRINTER_ENUM_LOCAL,
        PRINTER_INFO_4W,
    };

    use crate::error::DeviceError;

    /// The Win32 error code for an unknown printer name.
    const ERROR_INVALID_PRINTER_NAME: u32 = 1801;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn last_error(call: &'static str) -> DeviceError {
        // SAFETY: GetLastError has no preconditions.
        let code = unsafe { GetLastError() };
        DeviceError::Spooler { call, code }
    }

    /// Closes the printer handle on drop.
    struct Printer(HANDLE);

    impl Drop for Printer {
        fn drop(&mut self) {
            // SAFETY: the handle came from a successful OpenPrinterW call and
            // this is the only place that closes it.
            unsafe {
                ClosePrinter(self.0);
            }
        }
    }

    /// Ends the document on drop unless `finish` ran.
    struct Doc<'a> {
        printer: &'a Printer,
        open: bool,
    }

    impl Doc<'_> {
        fn finish(&mut self) -> Result<(), DeviceError> {
            self.open = false;
            // SAFETY: the printer handle is valid and a document is open.
            if unsafe { EndDocPrinter(self.printer.0) } == 0 {
                return Err(last_error("EndDocPrinter"));
            }
            Ok(())
        }
    }

    impl Drop for Doc<'_> {
        fn drop(&mut self) {
            if self.open {
                // SAFETY: the printer handle is valid and a document is open.
                unsafe {
                    EndDocPrinter(self.printer.0);
                }
            }
        }
    }

    /// Ends the page on drop unless `finish` ran.
    struct Page<'a> {
        printer: &'a Printer,
        open: bool,
    }

    impl Page<'_> {
        fn finish(&mut self) -> Result<(), DeviceError> {
            self.open = false;
            // SAFETY: the printer handle is valid and a page is open.
            if unsafe { EndPagePrinter(self.printer.0) } == 0 {
                return Err(last_error("EndPagePrinter"));
            }
            Ok(())
        }
    }

    impl Drop for Page<'_> {
        fn drop(&mut self) {
            if self.open {
                // SAFETY: the printer handle is valid and a page is open.
                unsafe {
                    EndPagePrinter(self.printer.0);
                }
            }
        }
    }

    pub fn send(name: &str, bytes: &[u8]) -> Result<(), DeviceError> {
        let wname = wide(name);
        let mut handle: HANDLE = null_mut();
        // SAFETY: `wname` is a NUL-terminated UTF-16 string that lives for the
        // call. `handle` is a valid out pointer. Null defaults are allowed.
        let ok = unsafe { OpenPrinterW(wname.as_ptr(), &mut handle, null()) };
        if ok == 0 || handle.is_null() {
            // SAFETY: GetLastError has no preconditions.
            let code = unsafe { GetLastError() };
            if code == ERROR_INVALID_PRINTER_NAME {
                return Err(DeviceError::PrinterNotFound(name.to_string()));
            }
            return Err(DeviceError::Spooler {
                call: "OpenPrinterW",
                code,
            });
        }
        let printer = Printer(handle);

        let mut doc_name = wide("Rasidu POS");
        let mut datatype = wide("RAW");
        let info = DOC_INFO_1W {
            pDocName: doc_name.as_mut_ptr(),
            pOutputFile: null_mut(),
            pDatatype: datatype.as_mut_ptr(),
        };
        // SAFETY: the handle is valid. `info` and the strings it points to live
        // for the call. Level 1 matches DOC_INFO_1W.
        let job = unsafe { StartDocPrinterW(printer.0, 1, &info) };
        if job == 0 {
            return Err(last_error("StartDocPrinterW"));
        }
        let mut doc = Doc {
            printer: &printer,
            open: true,
        };

        // SAFETY: the handle is valid and a document is open.
        if unsafe { StartPagePrinter(printer.0) } == 0 {
            return Err(last_error("StartPagePrinter"));
        }
        let mut page = Page {
            printer: &printer,
            open: true,
        };

        let mut rest = bytes;
        while !rest.is_empty() {
            let chunk_len = rest.len().min(64 * 1024);
            let chunk_u32 = u32::try_from(chunk_len).unwrap_or(64 * 1024);
            let mut written: u32 = 0;
            // SAFETY: the handle is valid, the buffer pointer and length describe
            // a live slice, and `written` is a valid out pointer.
            let ok = unsafe {
                WritePrinter(
                    printer.0,
                    rest.as_ptr() as *const c_void,
                    chunk_u32,
                    &mut written,
                )
            };
            if ok == 0 {
                return Err(last_error("WritePrinter"));
            }
            if written == 0 {
                return Err(DeviceError::Spooler {
                    call: "WritePrinter",
                    code: 0,
                });
            }
            let n = (written as usize).min(rest.len());
            rest = &rest[n..];
        }

        page.finish()?;
        doc.finish()?;
        drop(page);
        drop(doc);
        drop(printer);
        Ok(())
    }

    pub fn list() -> Vec<String> {
        let flags = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
        let mut needed: u32 = 0;
        let mut returned: u32 = 0;
        // Retry because the list can grow between the size call and the data call.
        for _ in 0..3 {
            // SAFETY: a null buffer with size 0 asks for the needed size only.
            let ok = unsafe {
                EnumPrintersW(flags, null(), 4, null_mut(), 0, &mut needed, &mut returned)
            };
            if ok != 0 && needed == 0 {
                return Vec::new();
            }
            // SAFETY: GetLastError has no preconditions.
            if ok == 0 && unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER {
                return Vec::new();
            }
            // Use u64 storage so that the PRINTER_INFO_4W records are aligned.
            let words = (needed as usize).div_ceil(8);
            let mut buf: Vec<u64> = vec![0; words.max(1)];
            let size = u32::try_from(buf.len() * 8).unwrap_or(needed);
            // SAFETY: `buf` has at least `size` writable bytes and correct
            // alignment for PRINTER_INFO_4W.
            let ok = unsafe {
                EnumPrintersW(
                    flags,
                    null(),
                    4,
                    buf.as_mut_ptr() as *mut u8,
                    size,
                    &mut needed,
                    &mut returned,
                )
            };
            if ok == 0 {
                // SAFETY: GetLastError has no preconditions.
                if unsafe { GetLastError() } == ERROR_INSUFFICIENT_BUFFER {
                    continue;
                }
                return Vec::new();
            }
            let count = returned as usize;
            let max_count = buf.len() * 8 / std::mem::size_of::<PRINTER_INFO_4W>();
            let count = count.min(max_count);
            let infos = buf.as_ptr() as *const PRINTER_INFO_4W;
            let mut names = Vec::with_capacity(count);
            for i in 0..count {
                // SAFETY: the spooler wrote `returned` records at the start of
                // `buf`, and `i` is below that count and inside the buffer.
                let info = unsafe { &*infos.add(i) };
                if info.pPrinterName.is_null() {
                    continue;
                }
                // SAFETY: pPrinterName points to a NUL-terminated UTF-16 string
                // inside `buf`, which is still alive.
                let name = unsafe { wide_to_string(info.pPrinterName) };
                if !name.is_empty() {
                    names.push(name);
                }
            }
            return names;
        }
        Vec::new()
    }

    /// Reads a NUL-terminated UTF-16 string.
    ///
    /// # Safety
    /// `p` must point to a valid NUL-terminated UTF-16 string.
    unsafe fn wide_to_string(p: *const u16) -> String {
        let mut len = 0usize;
        // SAFETY: the caller guarantees a NUL terminator.
        while unsafe { *p.add(len) } != 0 {
            len += 1;
        }
        // SAFETY: `len` units before the terminator are readable.
        let slice = unsafe { std::slice::from_raw_parts(p, len) };
        String::from_utf16_lossy(slice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tcp_default_port() {
        assert_eq!(
            normalize_tcp_addr("192.168.1.50").ok().as_deref(),
            Some("192.168.1.50:9100")
        );
        assert_eq!(
            normalize_tcp_addr("printer:9101").ok().as_deref(),
            Some("printer:9101")
        );
        assert_eq!(
            normalize_tcp_addr("::1").ok().as_deref(),
            Some("[::1]:9100")
        );
        assert_eq!(
            normalize_tcp_addr("[::1]").ok().as_deref(),
            Some("[::1]:9100")
        );
        assert_eq!(
            normalize_tcp_addr("[::1]:9200").ok().as_deref(),
            Some("[::1]:9200")
        );
        assert!(normalize_tcp_addr("  ").is_err());
    }

    #[test]
    fn tcp_sends_bytes() {
        let listener = match std::net::TcpListener::bind("127.0.0.1:0") {
            Ok(l) => l,
            Err(_) => return,
        };
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        let handle = std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Ok((mut s, _)) = listener.accept() {
                let _ = std::io::Read::read_to_end(&mut s, &mut buf);
            }
            buf
        });
        let r = send_raw(
            &PrinterTarget::Tcp(format!("127.0.0.1:{port}")),
            b"\x1b@hello",
        );
        assert!(r.is_ok(), "{r:?}");
        let got = handle.join().unwrap_or_default();
        assert_eq!(got, b"\x1b@hello");
    }

    #[test]
    fn path_writes_file() {
        let p =
            std::env::temp_dir().join(format!("rasidu-devices-test-{}.bin", std::process::id()));
        let ps = p.to_string_lossy().to_string();
        assert!(send_raw(&PrinterTarget::Path(ps.clone()), b"long content here").is_ok());
        assert!(send_raw(&PrinterTarget::Path(ps), b"short").is_ok());
        assert_eq!(std::fs::read(&p).unwrap_or_default(), b"short");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn empty_targets_fail() {
        assert!(send_raw(&PrinterTarget::System(" ".into()), b"x").is_err());
        assert!(send_raw(&PrinterTarget::Path("".into()), b"x").is_err());
    }
}
