//! Small questions to the operating system that GPUI does not answer.

#[cfg(windows)]
mod imp {
    use windows::Win32::{
        Foundation::FILETIME,
        Globalization::GetUserDefaultLocaleName,
        Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1},
        System::{
            ProcessStatus::{
                K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
            },
            Threading::{
                GetCurrentProcess, GetCurrentThread, GetProcessTimes, SetThreadPriority,
                THREAD_PRIORITY_ABOVE_NORMAL,
            },
        },
        UI::WindowsAndMessaging::{
            GetSystemMetrics, SM_REMOTESESSION, SPI_GETCLIENTAREAANIMATION,
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
        },
    };

    pub fn is_remote_session() -> bool {
        // SAFETY: takes no pointers.
        unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 }
    }

    /// Memory of the graphics adapter that GPUI draws with. Integrated ones have next to none.
    pub fn dedicated_video_memory() -> u64 {
        // SAFETY: plain COM calls, the description is returned by value.
        unsafe {
            CreateDXGIFactory1::<IDXGIFactory1>()
                .and_then(|factory| factory.EnumAdapters1(0))
                .and_then(|adapter| adapter.GetDesc1())
                .map_or(0, |desc| desc.DedicatedVideoMemory as u64)
        }
    }

    /// The thread that draws goes first when the computer is busy; the rest of the process does
    /// not, so background work never slows down other programs.
    pub fn keep_frames_on_time() {
        // SAFETY: the pseudo handle of the current thread needs no closing.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL).ok() };
    }

    /// Like "ro-RO".
    pub fn locale() -> String {
        let mut name = [0u16; 85];
        // SAFETY: the buffer has the documented maximum length.
        let length = unsafe { GetUserDefaultLocaleName(&mut name) };
        String::from_utf16_lossy(&name[..(length.max(1) - 1) as usize])
    }

    fn process_times() -> [u64; 4] {
        let mut times = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut times;
        // SAFETY: all four outputs are valid for the call.
        unsafe { GetProcessTimes(GetCurrentProcess(), created, exited, kernel, user).ok() };
        times.map(|t| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime))
    }

    /// Processor time used so far.
    pub fn cpu_ms() -> f64 {
        let [.., kernel, user] = process_times();
        (kernel + user) as f64 / 1e4
    }

    /// From the start of the process to `at`.
    pub fn since_start_ms(at: std::time::Instant) -> f64 {
        const EPOCH: u64 = 116_444_736_000_000_000;
        let started = process_times()[0].saturating_sub(EPOCH) as f64 / 1e4;
        super::unix_ms() - at.elapsed().as_secs_f64() * 1000.0 - started
    }

    pub fn private_mb() -> f64 {
        let mut memory = PROCESS_MEMORY_COUNTERS_EX::default();
        let size = size_of_val(&memory) as u32;
        // SAFETY: the extended structure starts with the basic one, and its size is passed.
        unsafe {
            let _ = K32GetProcessMemoryInfo(
                GetCurrentProcess(),
                (&raw mut memory).cast::<PROCESS_MEMORY_COUNTERS>(),
                size,
            );
        }
        memory.PrivateUsage as f64 / 1e6
    }

    /// "Show animations in Windows".
    pub fn reduce_motion() -> bool {
        let mut animate = windows::core::BOOL(1);
        // SAFETY: the setting is a BOOL, which is what the pointer refers to.
        let asked = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some((&raw mut animate).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default(),
            )
        };
        asked.is_ok() && !animate.as_bool()
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn is_remote_session() -> bool {
        false
    }

    pub fn dedicated_video_memory() -> u64 {
        0
    }

    pub fn reduce_motion() -> bool {
        false
    }

    pub fn keep_frames_on_time() {}

    pub fn locale() -> String {
        std::env::var("LC_ALL")
            .or_else(|_| std::env::var("LANG"))
            .unwrap_or_default()
    }

    pub fn cpu_ms() -> f64 {
        0.0
    }

    pub fn since_start_ms(_: std::time::Instant) -> f64 {
        0.0
    }

    pub fn private_mb() -> f64 {
        0.0
    }
}

pub use imp::*;

/// The installer leaves its uninstaller next to the program; a portable copy has none.
pub fn is_installed() -> bool {
    std::env::current_exe()
        .is_ok_and(|exe| exe.with_file_name("Uninstall Network Doctor.exe").is_file())
}

/// Starts the downloaded installer and returns as soon as it runs on its own.
pub fn start_installer(file: &std::path::Path) -> std::io::Result<()> {
    std::process::Command::new(file)
        .args(["--updated", "--force-run"])
        .spawn()
        .map(drop)
}

pub fn unix_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |t| t.as_secs_f64() * 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_installer_is_an_error_and_a_loose_copy_is_not_installed() {
        assert!(start_installer(std::path::Path::new("Z:/no/such/setup.exe")).is_err());
        assert!(!is_installed());
    }
}
