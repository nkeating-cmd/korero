//! Kōrero 1.57 (security scan, 11 Dec 2026): who is listening on a loopback
//! port before text or a key is sent there.
//!
//! A clean-up or notes provider on this computer (a user's own Ollama, LM
//! Studio, llama.cpp) is reached at 127.0.0.1 or localhost. When that server
//! is not running, any other program can take its port, including one run by
//! another account on a shared PC, and it would then receive the transcript
//! and choose the text that is pasted back. Before sending, Kōrero reads the
//! owner of every listening socket on the port from Windows' TCP tables and
//! refuses when one belongs to another person's account.
//!
//! Allowed owners: this account (an elevated process of the same person
//! included), and Windows service accounts (LocalSystem, LocalService,
//! NetworkService and per-service virtual accounts), so an Ollama installed
//! as a Windows service keeps working. A standard account cannot run code as
//! any of those. Anything else, including an owner Windows will not name, is
//! refused with a message that says what to do.
//!
//! Other systems keep the earlier behaviour (no check).

/// Plain words for a refused send. The port's owner is not named: the log
/// carries the detail.
pub const NOT_YOURS: &str = "Another account on this computer is listening on the address your clean-up uses, so the text wasn't sent to it. Start your own AI server (for example Ollama), or check the address in Settings.";

/// Refuse a send to a loopback `base_url` when a socket listening on its
/// port belongs to another person's account. Addresses that aren't on this
/// computer, and ports nobody listens on, pass.
pub fn check(base_url: &str) -> Result<(), String> {
    if !crate::commands::history::is_loopback_url(base_url) {
        return Ok(());
    }
    // Kōrero's own runtime is checked more strictly: its listener must be
    // the very process Kōrero started (local_runtime::listener_is_child).
    if crate::local_runtime::could_be_ours(base_url) {
        return Ok(());
    }
    let Some(port) = port_of(base_url) else {
        return Ok(());
    };
    check_port(port)
}

#[cfg(windows)]
fn check_port(port: u16) -> Result<(), String> {
    let Some(pids) = win::listener_pids(port) else {
        log::warn!("loopback guard: couldn't read the TCP tables; port {port} not checked");
        return Ok(());
    };
    let me = std::process::id();
    let others: Vec<u32> = pids.into_iter().filter(|p| *p != me).collect();
    if others.is_empty() {
        return Ok(());
    }
    let procs = win::processes();
    let ours = procs.get(&me).and_then(|p| p.sid.clone());
    for pid in others {
        let (session, owner) = procs
            .get(&pid)
            .map(|p| (Some(p.session), p.sid.clone()))
            .unwrap_or((None, None));
        if !owner_allowed(owner.as_deref(), session, ours.as_deref()) {
            log::warn!(
                "loopback guard: port {port} is held by pid {pid} (session {session:?}) owned by {}; not sending",
                owner.as_deref().unwrap_or("an account Windows didn't name")
            );
            return Err(NOT_YOURS.to_string());
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn check_port(_port: u16) -> Result<(), String> {
    Ok(())
}

/// Whether a listener owned by `owner` (a SID string) in Windows session
/// `session` may receive text for a process running as `ours`.
///
/// Windows names the account only of processes this one may open, so a
/// service running as LocalSystem comes back unnamed when Kōrero isn't
/// elevated (checked on Legion: RPC, SMB and the Ollama-as-service case all
/// unnamed). An unnamed owner is allowed only in session 0, where services
/// run; another person's programs run in their own session.
fn owner_allowed(owner: Option<&str>, session: Option<u32>, ours: Option<&str>) -> bool {
    let Some(owner) = owner else {
        return session == Some(0);
    };
    if ours.is_some_and(|o| o == owner) {
        return true;
    }
    // LocalSystem, LocalService, NetworkService, and NT SERVICE\<name>.
    matches!(owner, "S-1-5-18" | "S-1-5-19" | "S-1-5-20") || owner.starts_with("S-1-5-80-")
}

/// The port in an address such as `http://127.0.0.1:11434/v1`, with the
/// scheme's default when none is written.
fn port_of(base_url: &str) -> Option<u16> {
    let url = reqwest::Url::parse(base_url.trim()).ok()?;
    url.port_or_known_default()
}

#[cfg(windows)]
pub(crate) mod win {
    use std::collections::HashMap;
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCP6TABLE_OWNER_PID, MIB_TCPROW_OWNER_PID,
        TCP_TABLE_OWNER_PID_LISTENER,
    };

    const AF_INET: u32 = 2;
    const AF_INET6: u32 = 23;

    /// Read one TCP listener table into a u32-aligned buffer.
    fn table(family: u32) -> Option<Vec<u32>> {
        const NO_ERROR: u32 = 0;
        const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
        let mut size: u32 = 16 << 10;
        for _ in 0..4 {
            let mut buf = vec![0u32; (size as usize).div_ceil(4)];
            // SAFETY: `buf` holds `size` bytes and outlives the call.
            let rc = unsafe {
                GetExtendedTcpTable(
                    buf.as_mut_ptr().cast(),
                    &mut size,
                    0,
                    family,
                    TCP_TABLE_OWNER_PID_LISTENER,
                    0,
                )
            };
            match rc {
                NO_ERROR => return Some(buf),
                ERROR_INSUFFICIENT_BUFFER => continue,
                _ => return None,
            }
        }
        None
    }

    /// The processes listening on `port` on IPv4 127.0.0.1 or every address.
    pub fn listener_pid_v4(port: u16) -> Option<Option<u32>> {
        let buf = table(AF_INET)?;
        let loopback = u32::from_ne_bytes([127, 0, 0, 1]);
        // SAFETY: on success the buffer holds a MIB_TCPTABLE_OWNER_PID whose
        // dwNumEntries rows follow the count inside the bytes written.
        let rows = unsafe {
            let n = *buf.as_ptr() as usize;
            let first = buf.as_ptr().add(1).cast::<MIB_TCPROW_OWNER_PID>();
            std::slice::from_raw_parts(first, n)
        };
        Some(
            rows.iter()
                .find(|r| {
                    u16::from_be(r.dwLocalPort as u16) == port
                        && (r.dwLocalAddr == loopback || r.dwLocalAddr == 0)
                })
                .map(|r| r.dwOwningPid),
        )
    }

    /// Every process listening on `port` on 127.0.0.1, ::1, or every address
    /// of either family ("localhost" can reach either).
    pub fn listener_pids(port: u16) -> Option<Vec<u32>> {
        let mut pids = Vec::new();
        let v4 = table(AF_INET)?;
        // SAFETY: as in listener_pid_v4.
        let rows = unsafe {
            let n = *v4.as_ptr() as usize;
            std::slice::from_raw_parts(v4.as_ptr().add(1).cast::<MIB_TCPROW_OWNER_PID>(), n)
        };
        let loopback = u32::from_ne_bytes([127, 0, 0, 1]);
        pids.extend(
            rows.iter()
                .filter(|r| {
                    u16::from_be(r.dwLocalPort as u16) == port
                        && (r.dwLocalAddr == loopback || r.dwLocalAddr == 0)
                })
                .map(|r| r.dwOwningPid),
        );
        let v6 = table(AF_INET6)?;
        // SAFETY: on success the buffer holds a MIB_TCP6TABLE_OWNER_PID; its
        // rows start at the `table` field, after the count and padding.
        let rows6 = unsafe {
            let t = v6.as_ptr().cast::<MIB_TCP6TABLE_OWNER_PID>();
            let n = (*t).dwNumEntries as usize;
            let first = std::ptr::addr_of!((*t).table).cast::<MIB_TCP6ROW_OWNER_PID>();
            std::slice::from_raw_parts(first, n)
        };
        let mut v6_loopback = [0u8; 16];
        v6_loopback[15] = 1;
        pids.extend(
            rows6
                .iter()
                .filter(|r| {
                    u16::from_be(r.dwLocalPort as u16) == port
                        && (r.ucLocalAddr == v6_loopback || r.ucLocalAddr == [0u8; 16])
                })
                .map(|r| r.dwOwningPid),
        );
        pids.sort_unstable();
        pids.dedup();
        Some(pids)
    }

    /// A process's Windows session and account (as a SID string, `None`
    /// when Windows didn't give it).
    pub struct Proc {
        pub session: u32,
        pub sid: Option<String>,
    }

    /// Every process on this computer, from the terminal services list.
    pub fn processes() -> HashMap<u32, Proc> {
        use windows_sys::Win32::Foundation::{LocalFree, HLOCAL};
        use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
        use windows_sys::Win32::System::RemoteDesktop::{
            WTSEnumerateProcessesExW, WTSFreeMemoryExW, WTSTypeProcessInfoLevel1,
            WTS_CURRENT_SERVER_HANDLE, WTS_PROCESS_INFO_EXW,
        };
        const WTS_ANY_SESSION: u32 = 0xFFFF_FFFE;

        let mut out = HashMap::new();
        let mut level: u32 = 1;
        let mut info: windows_sys::core::PWSTR = std::ptr::null_mut();
        let mut count: u32 = 0;
        // SAFETY: out-pointers are valid; the memory is freed below with the
        // matching WTSFreeMemoryExW.
        let ok = unsafe {
            WTSEnumerateProcessesExW(
                WTS_CURRENT_SERVER_HANDLE,
                &mut level,
                WTS_ANY_SESSION,
                &mut info,
                &mut count,
            )
        };
        if ok == 0 || info.is_null() {
            return out;
        }
        // SAFETY: level 1 returns `count` WTS_PROCESS_INFO_EXW records.
        let procs = unsafe {
            std::slice::from_raw_parts(info.cast::<WTS_PROCESS_INFO_EXW>(), count as usize)
        };
        for p in procs {
            let sid = if p.pUserSid.is_null() {
                None
            } else {
                let mut s: windows_sys::core::PWSTR = std::ptr::null_mut();
                // SAFETY: pUserSid is a valid SID inside the WTS buffer; the
                // string is freed with LocalFree as the API requires.
                unsafe {
                    if ConvertSidToStringSidW(p.pUserSid, &mut s) != 0 && !s.is_null() {
                        let mut len = 0;
                        while *s.add(len) != 0 {
                            len += 1;
                        }
                        let text = String::from_utf16_lossy(std::slice::from_raw_parts(s, len));
                        LocalFree(s as HLOCAL);
                        Some(text)
                    } else {
                        None
                    }
                }
            };
            out.insert(
                p.ProcessId,
                Proc {
                    session: p.SessionId,
                    sid,
                },
            );
        }
        // SAFETY: frees the buffer WTSEnumerateProcessesExW returned.
        unsafe {
            WTSFreeMemoryExW(WTSTypeProcessInfoLevel1, info as *const _, count);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owners_that_may_receive_text() {
        let me = Some("S-1-5-21-1-2-3-1001");
        let s1 = Some(1);
        assert!(owner_allowed(Some("S-1-5-21-1-2-3-1001"), s1, me));
        assert!(
            owner_allowed(Some("S-1-5-18"), Some(0), me),
            "LocalSystem service"
        );
        assert!(
            owner_allowed(Some("S-1-5-20"), Some(0), me),
            "NetworkService"
        );
        assert!(
            owner_allowed(Some("S-1-5-80-123-456"), Some(0), me),
            "NT SERVICE\\x"
        );
        assert!(
            owner_allowed(None, Some(0), me),
            "unnamed service in session 0"
        );
        assert!(
            !owner_allowed(Some("S-1-5-21-1-2-3-1002"), Some(2), me),
            "another person"
        );
        assert!(
            !owner_allowed(Some("S-1-5-21-1-2-3-1002"), Some(0), me),
            "another person, even in session 0"
        );
        assert!(
            !owner_allowed(None, Some(2), me),
            "unnamed, another person's session"
        );
        assert!(
            !owner_allowed(None, None, me),
            "a process Windows didn't list"
        );
        assert!(!owner_allowed(Some("S-1-5-21-1-2-3-1001"), s1, None));
    }

    #[test]
    fn only_loopback_addresses_are_checked() {
        assert!(check("https://api.openai.com/v1").is_ok());
        assert_eq!(port_of("http://127.0.0.1:11434/v1"), Some(11434));
        assert_eq!(port_of("http://localhost/v1"), Some(80));
    }

    /// This process listening on a port passes; the TCP and process tables
    /// name it as this account.
    #[cfg(windows)]
    #[test]
    fn our_own_listener_passes_and_is_found() {
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        assert_eq!(win::listener_pids(port), Some(vec![std::process::id()]));
        assert_eq!(win::listener_pid_v4(port), Some(Some(std::process::id())));
        assert!(check(&format!("http://127.0.0.1:{port}/v1")).is_ok());
        let procs = win::processes();
        assert!(
            procs
                .get(&std::process::id())
                .is_some_and(|p| p.sid.is_some()),
            "our own account is named"
        );
    }

    /// Diagnostic, run by hand: who Windows says owns every listener on
    /// this computer, and whether each would be allowed.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn print_listener_owners() {
        let procs = win::processes();
        let me = procs.get(&std::process::id()).and_then(|p| p.sid.clone());
        for port in [135u16, 445, 11434, 11435, 5040, 7680] {
            if let Some(pids) = win::listener_pids(port) {
                for pid in pids {
                    let p = procs.get(&pid);
                    let (s, o) = (p.map(|p| p.session), p.and_then(|p| p.sid.clone()));
                    println!(
                        "port {port} pid {pid} session {s:?} owner {o:?} allowed {}",
                        owner_allowed(o.as_deref(), s, me.as_deref())
                    );
                }
            }
        }
        let unnamed: Vec<u32> = procs
            .values()
            .filter(|p| p.sid.is_none())
            .map(|p| p.session)
            .collect();
        println!(
            "processes: {}, unnamed: {}, unnamed outside session 0: {}",
            procs.len(),
            unnamed.len(),
            unnamed.iter().filter(|s| **s != 0).count()
        );
    }
}
