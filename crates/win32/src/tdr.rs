//! Windows Event Log (`EvtSubscribe`) watcher for display-driver resets / TDRs (§5.C, §9 O-5).
//!
//! Verified on Windows 11 Build 26300 (RTX 5070 Ti):
//! - `Display` Event ID `4101` (WDDM TDR recovery warning)
//! - `nvlddmkm` Event IDs `13`, `14`, `153` (NVIDIA driver graphics/GPU reset errors)

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use millivolt_shared::{TdrEvent, TdrEventKind, TdrEventSource};
use windows::Win32::System::EventLog::{
    EVT_HANDLE, EVT_SUBSCRIBE_NOTIFY_ACTION, EvtClose, EvtRender, EvtRenderEventXml, EvtSubscribe,
    EvtSubscribeActionDeliver, EvtSubscribeToFutureEvents,
};
use windows::core::PCWSTR;

use crate::{Win32Error, to_wide_str};

/// XPath query selecting NVIDIA/WDDM display-driver reset events on the `System` channel (§9 O-5).
pub const TDR_EVENT_XPATH: &str = "*[System[(Provider[@Name='Display'] and EventID=4101) or (Provider[@Name='nvlddmkm'] and (EventID=13 or EventID=14 or EventID=153))]]";

/// Parse rendered Event Log XML into a typed [`TdrEvent`].
pub fn parse_tdr_event_xml(xml: &str, now_unix_s: u64) -> Option<TdrEvent> {
    let is_display =
        xml.contains("Provider Name='Display'") || xml.contains("Provider Name=\"Display\"");
    let is_nvlddmkm =
        xml.contains("Provider Name='nvlddmkm'") || xml.contains("Provider Name=\"nvlddmkm\"");

    let event_id = extract_event_id(xml)?;
    let kind = if is_display && event_id == 4101 {
        TdrEventKind::Display4101
    } else if is_nvlddmkm && event_id == 13 {
        TdrEventKind::Nvlddmkm13
    } else if is_nvlddmkm && event_id == 14 {
        TdrEventKind::Nvlddmkm14
    } else if is_nvlddmkm && event_id == 153 {
        TdrEventKind::Nvlddmkm153
    } else {
        return None;
    };

    Some(TdrEvent {
        timestamp_unix_s: now_unix_s,
        kind,
    })
}

fn extract_event_id(xml: &str) -> Option<u32> {
    let start = xml.find("<EventID")?;
    let after_open = &xml[start..];
    let gt = after_open.find('>')?;
    let value_start = &after_open[gt + 1..];
    let end = value_start.find("</EventID>")?;
    value_start[..end].trim().parse::<u32>().ok()
}

struct SubscriptionContext {
    queue: Arc<Mutex<VecDeque<TdrEvent>>>,
}

// SAFETY: Win32 Event Log callback invoked on an OS threadpool thread for each matching event.
// `context` points to a leaked `Box<SubscriptionContext>` kept alive until `WindowsTdrWatcher::drop`
// closes the subscription handle first.
unsafe extern "system" fn evt_callback(
    action: EVT_SUBSCRIBE_NOTIFY_ACTION,
    context: *const c_void,
    event: EVT_HANDLE,
) -> u32 {
    if action != EvtSubscribeActionDeliver || context.is_null() {
        return 0;
    }

    // SAFETY: `context` is valid while subscription is open (`EvtClose` drains callbacks before drop).
    let ctx = unsafe { &*(context as *const SubscriptionContext) };

    let mut used = 0u32;
    let mut prop_count = 0u32;
    // First call probes required buffer size.
    // SAFETY: Passing `None` buffer with size 0 is the documented `EvtRender` sizing pattern.
    let _ = unsafe {
        EvtRender(
            EVT_HANDLE::default(),
            event,
            EvtRenderEventXml.0,
            0,
            None,
            &mut used,
            &mut prop_count,
        )
    };
    if used == 0 || used > 65_536 {
        return 0;
    }

    let u16_len = (used as usize).div_ceil(2);
    let mut buf = vec![0u16; u16_len];
    // SAFETY: `buf` has at least `used` bytes allocated.
    let ok = unsafe {
        EvtRender(
            EVT_HANDLE::default(),
            event,
            EvtRenderEventXml.0,
            (buf.len() * 2) as u32,
            Some(buf.as_mut_ptr().cast()),
            &mut used,
            &mut prop_count,
        )
    }
    .is_ok();

    if ok {
        let nul_pos = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let xml = String::from_utf16_lossy(&buf[..nul_pos]);
        let now_s = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if let Some(ev) = parse_tdr_event_xml(&xml, now_s)
            && let Ok(mut q) = ctx.queue.lock()
        {
            q.push_back(ev);
        }
    }

    0
}

/// Live `EvtSubscribe`-backed TDR event watcher.
pub struct WindowsTdrWatcher {
    handle: EVT_HANDLE,
    ctx_ptr: *mut SubscriptionContext,
    queue: Arc<Mutex<VecDeque<TdrEvent>>>,
}

// SAFETY: `EVT_HANDLE` is closed only once in `Drop`; `queue` is `Arc<Mutex<...>>`.
unsafe impl Send for WindowsTdrWatcher {}
// SAFETY: Shared references only access `self.queue` (synchronized by `Mutex`).
unsafe impl Sync for WindowsTdrWatcher {}

impl WindowsTdrWatcher {
    pub fn start() -> Result<Self, Win32Error> {
        let channel = to_wide_str("System");
        let query = to_wide_str(TDR_EVENT_XPATH);
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let ctx_box = Box::new(SubscriptionContext {
            queue: Arc::clone(&queue),
        });
        let ctx_ptr = Box::into_raw(ctx_box);

        // SAFETY: `channel` and `query` are null-terminated; `ctx_ptr` outlives the subscription handle.
        let handle_res = unsafe {
            EvtSubscribe(
                EVT_HANDLE::default(),
                None,
                PCWSTR(channel.as_ptr()),
                PCWSTR(query.as_ptr()),
                EVT_HANDLE::default(),
                Some(ctx_ptr.cast()),
                Some(evt_callback),
                EvtSubscribeToFutureEvents.0,
            )
        };

        match handle_res {
            Ok(handle) => Ok(Self {
                handle,
                ctx_ptr,
                queue,
            }),
            Err(e) => {
                // SAFETY: Subscription was never created, so reclaim `ctx_ptr` immediately.
                unsafe {
                    drop(Box::from_raw(ctx_ptr));
                }
                Err(Win32Error::Api {
                    api: "EvtSubscribe",
                    message: e.to_string(),
                })
            }
        }
    }
}

impl TdrEventSource for WindowsTdrWatcher {
    fn drain_events(&self) -> Vec<TdrEvent> {
        match self.queue.lock() {
            Ok(mut q) => q.drain(..).collect(),
            Err(_) => Vec::new(),
        }
    }
}

impl Drop for WindowsTdrWatcher {
    fn drop(&mut self) {
        if self.handle.0 != 0 {
            // SAFETY: `EvtClose` cancels the subscription and waits for any in-flight callback to exit.
            unsafe {
                let _ = EvtClose(self.handle);
            }
            self.handle = EVT_HANDLE::default();
        }
        if !self.ctx_ptr.is_null() {
            // SAFETY: Subscription is closed above; no callbacks can dereference `ctx_ptr`.
            unsafe {
                drop(Box::from_raw(self.ctx_ptr));
            }
            self.ctx_ptr = std::ptr::null_mut();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_live_nvlddmkm_153_and_13_xml() {
        let xml_153 = "<Event><System><Provider Name='nvlddmkm'/><EventID Qualifiers='0'>153</EventID></System></Event>";
        let ev = parse_tdr_event_xml(xml_153, 1_700_000_000).expect("should match 153");
        assert_eq!(ev.kind, TdrEventKind::Nvlddmkm153);
        assert_eq!(ev.timestamp_unix_s, 1_700_000_000);

        let xml_13 = "<Event><System><Provider Name='nvlddmkm'/><EventID Qualifiers='49322'>13</EventID></System></Event>";
        let ev13 = parse_tdr_event_xml(xml_13, 1_700_000_001).expect("should match 13");
        assert_eq!(ev13.kind, TdrEventKind::Nvlddmkm13);

        let xml_4101 =
            "<Event><System><Provider Name='Display'/><EventID>4101</EventID></System></Event>";
        let ev4101 = parse_tdr_event_xml(xml_4101, 1_700_000_002).expect("should match 4101");
        assert_eq!(ev4101.kind, TdrEventKind::Display4101);

        let unrelated =
            "<Event><System><Provider Name='Display'/><EventID>4127</EventID></System></Event>";
        assert!(parse_tdr_event_xml(unrelated, 1_700_000_003).is_none());
    }
}
