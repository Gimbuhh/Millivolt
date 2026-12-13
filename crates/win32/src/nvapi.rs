//! Read-only NVAPI capability query for the same physical GPU 0 the tuner selects.
//! ABI and units: see docs/hardware-notes.md, "P0 memory offset range".
use crate::to_wide_str;
use millivolt_shared::MAX_MEM_OFFSET_MHZ;
use std::ffi::{CStr, c_void};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{PCSTR, PCWSTR};

const MEMORY: u32 = 4;
const EDITABLE: u32 = 1;

#[repr(C)]
#[derive(Default)]
struct Clock {
    domain: u32,
    kind: u32,
    flags: u32,
    delta: i32,
    min: i32,
    max: i32,
    data: [u32; 5],
}

#[repr(C)]
#[derive(Default)]
struct Pstate {
    id: u32,
    flags: u32,
    clocks: [Clock; 8],
    voltages: [[u32; 6]; 4],
}

#[repr(C)]
#[derive(Default)]
struct PstatesV1 {
    version: u32,
    flags: u32,
    states: u32,
    clocks: u32,
    voltages: u32,
    entries: [Pstate; 16],
}

#[repr(C)]
#[derive(Default)]
struct FrequenciesV2 {
    version: u32,
    kind: u32,
    domains: [[u32; 2]; 32],
}

const _: () = assert!(size_of::<PstatesV1>() == 7316 && size_of::<FrequenciesV2>() == 264);
const PSTATES_V1: u32 = (1 << 16) | size_of::<PstatesV1>() as u32;
const FREQUENCIES_V2: u32 = (2 << 16) | size_of::<FrequenciesV2>() as u32;

fn unique<T>(mut entries: impl Iterator<Item = T>) -> Option<T> {
    let entry = entries.next()?;
    entries.next().is_none().then_some(entry)
}

fn limit(states: &PstatesV1, frequencies: &FrequenciesV2) -> Option<i32> {
    if states.version != PSTATES_V1
        || frequencies.version != FREQUENCIES_V2
        // Only the low four bits are ClockType. Drivers can set upper bits on return.
        || frequencies.kind & 0xF != 1
        || states.flags & EDITABLE == 0
        || states.voltages > 4
    {
        return None;
    }
    let entries = states.entries.get(..states.states as usize)?;
    let p0 = unique(entries.iter().filter(|s| s.id == 0))?;
    let clocks = p0.clocks.get(..states.clocks as usize)?;
    let mem = unique(clocks.iter().filter(|c| c.domain == MEMORY))?;
    let [present, khz] = frequencies.domains[MEMORY as usize];
    if present & 1 == 0
        || p0.flags & EDITABLE == 0
        || mem.flags & EDITABLE == 0
        || mem.min > 0
        || mem.max <= 0
        || !(mem.min..=mem.max).contains(&mem.delta)
    {
        return None;
    }
    // ResolveMemory uses the integer factory base, regardless of current tuning.
    let base_mhz = (khz / 1000) as i32;
    let ceiling = (mem.max / 1000).min(base_mhz / 4).min(MAX_MEM_OFFSET_MHZ);
    (ceiling > 0).then_some(ceiling)
}

type Gpu = *mut c_void;
type Query = unsafe extern "C" fn(u32) -> *const c_void;
type Lifecycle = unsafe extern "C" fn() -> i32;
type Enumerate = unsafe extern "C" fn(*mut Gpu, *mut u32) -> i32;
type Name = unsafe extern "C" fn(Gpu, *mut u8) -> i32;
type Pci = unsafe extern "C" fn(Gpu, *mut u32, *mut u32, *mut u32, *mut u32) -> i32;
type GetStates = unsafe extern "C" fn(Gpu, *mut PstatesV1) -> i32;
type GetBase = unsafe extern "C" fn(Gpu, *mut FrequenciesV2) -> i32;

struct Module(HMODULE);
impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns one successful LoadLibraryExW reference.
        unsafe {
            let _ = FreeLibrary(self.0);
        }
    }
}

struct Session(Lifecycle);
impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: balances successful initialization before the module goes away.
        unsafe {
            (self.0)();
        }
    }
}

fn matches_card(name: &[u8], ids: [u32; 4], expected: (&str, &str)) -> bool {
    let [device, subsystem, revision, ext] = ids;
    !expected.0.is_empty()
        && device != 0
        && CStr::from_bytes_until_nul(name).is_ok_and(|s| s.to_bytes() == expected.0.as_bytes())
        && format!("{device:08X}-{subsystem:08X}-{revision:08X}-{ext:08X}") == expected.1
}

/// Maximum positive memory offset in tuner MHz. Never infer support from model or NVML.
pub fn memory_limit_mhz(name: &str, pci_ids: &str) -> Option<i32> {
    let dll = to_wide_str("nvapi64.dll");
    // SAFETY: null-terminated name, restricted to System32.
    let module = Module(unsafe {
        LoadLibraryExW(PCWSTR(dll.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?
    });
    // SAFETY: the module remains loaded through all queries and NvAPI_Unload.
    let query: Query = unsafe {
        let proc = GetProcAddress(module.0, PCSTR(c"nvapi_QueryInterface".as_ptr().cast()))?;
        std::mem::transmute::<unsafe extern "system" fn() -> isize, Query>(proc)
    };
    macro_rules! function {
        ($id:literal, $signature:ty) => {{
            // SAFETY: each ID below uses its matching NVAPI signature (NvApi.cs).
            let ptr = unsafe { query($id) };
            if ptr.is_null() {
                return None;
            }
            // SAFETY: non-null function address from the loaded NVAPI module.
            unsafe { std::mem::transmute::<*const c_void, $signature>(ptr) }
        }};
    }
    let init = function!(0x0150E828, Lifecycle);
    let unload = function!(0xD22BDD7E, Lifecycle);
    // SAFETY: NvAPI_Initialize has no arguments.
    if unsafe { init() } != 0 {
        return None;
    }
    let _session = Session(unload);
    let enumerate = function!(0xE5AC921F, Enumerate);
    let full_name = function!(0xCEEE8E9F, Name);
    let pci = function!(0x2DDFB66E, Pci);
    let get_states = function!(0x6FF81213, GetStates);
    let get_base = function!(0xDCB616C3, GetBase);
    let mut handles = [std::ptr::null_mut(); 64];
    let mut count = 0;
    // SAFETY: NVAPI_MAX_PHYSICAL_GPUS slots and writable count.
    if unsafe { enumerate(handles.as_mut_ptr(), &mut count) } != 0
        || !(1..=64).contains(&count)
        || handles[0].is_null()
    {
        return None;
    }
    let gpu = handles[0];
    let mut buffer = [0u8; 64];
    let mut ids = [0; 4];
    let [a, b, c, d] = &mut ids;
    // SAFETY: enumerated handle, NvAPI_ShortString buffer and four distinct u32 outputs.
    if unsafe { full_name(gpu, buffer.as_mut_ptr()) != 0 || pci(gpu, a, b, c, d) != 0 }
        || !matches_card(&buffer, ids, (name, pci_ids))
    {
        return None;
    }

    let mut states = PstatesV1 {
        version: PSTATES_V1,
        ..Default::default()
    };
    let mut base = FrequenciesV2 {
        version: FREQUENCIES_V2,
        kind: 1,
        ..Default::default()
    };
    // SAFETY: the versioned buffers have the exact C sizes checked above.
    if unsafe { get_states(gpu, &mut states) != 0 || get_base(gpu, &mut base) != 0 } {
        return None;
    }
    limit(&states, &base)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (PstatesV1, FrequenciesV2) {
        let mut states = PstatesV1 {
            version: PSTATES_V1,
            flags: 1,
            states: 2,
            clocks: 2,
            ..Default::default()
        };
        states.entries[0].id = 8;
        let p0 = &mut states.entries[1];
        p0.flags = 1;
        p0.clocks[1] = Clock {
            domain: MEMORY,
            flags: 1,
            min: -1_000_000,
            max: 3_000_000,
            ..Default::default()
        };
        let mut base = FrequenciesV2 {
            version: FREQUENCIES_V2,
            kind: 1,
            ..Default::default()
        };
        base.domains[4] = [1, 14_001_000];
        (states, base)
    }

    #[test]
    fn base_clock_type_uses_only_the_low_nibble() {
        let (s, mut base) = fixture();
        base.kind = 0x0100_0001; // RTX 5070 Ti, 621.47
        assert_eq!(limit(&s, &base), Some(3000));
        for other in [0, 2, 0x0100_0002] {
            base.kind = other;
            assert_eq!(limit(&s, &base), None);
        }
    }

    #[test]
    fn driver_base_and_service_limits_are_independent() {
        let (mut s, mut base) = fixture();
        assert_eq!(limit(&s, &base), Some(3000));
        s.entries[1].clocks[1].max = 1_499_999;
        assert_eq!(limit(&s, &base), Some(1499));
        s.entries[1].clocks[1].max = 6_000_000;
        base.domains[4][1] = 9_503_999;
        assert_eq!(limit(&s, &base), Some(2375));
        base.domains[4][1] = 18_000_000;
        assert_eq!(limit(&s, &base), Some(3500));
    }

    #[test]
    fn missing_read_only_or_ambiguous_data_disables_the_sweep() {
        let (s, mut base) = fixture();
        base.domains[4][0] = 0;
        assert_eq!(limit(&s, &base), None);
        base.domains[4] = [1, 0];
        assert_eq!(limit(&s, &base), None);
        let invalid: &[fn(&mut PstatesV1)] = &[
            |s| s.version = 0,
            |s| s.states = 17,
            |s| s.clocks = 9,
            |s| s.voltages = 5,
            |s| s.flags = 0,
            |s| s.entries[0].id = 0,
            |s| s.entries[1].id = 1,
            |s| s.entries[1].flags = 0,
            |s| s.entries[1].clocks[0].domain = MEMORY,
            |s| s.entries[1].clocks[1].flags = 0,
            |s| s.entries[1].clocks[1].domain = 0,
            |s| s.entries[1].clocks[1].min = 10,
            |s| s.entries[1].clocks[1].max = 0,
        ];
        for corrupt in invalid {
            let (mut s, base) = fixture();
            corrupt(&mut s);
            assert_eq!(limit(&s, &base), None);
        }
    }

    #[test]
    fn identity_requires_full_name_and_all_pci_fields() {
        let ids = [0x2C0510DE, 0, 0xA1, 0x2C05];
        let expected = ("Mock RTX", "2C0510DE-00000000-000000A1-00002C05");
        assert!(matches_card(b"Mock RTX\0", ids, expected));
        assert!(!matches_card(b"Mock RTX", ids, expected));
        assert!(!matches_card(b"Other RTX\0", ids, expected));
        for n in 0..4 {
            let mut changed = ids;
            changed[n] ^= 1;
            assert!(!matches_card(b"Mock RTX\0", changed, expected));
        }
    }
}
