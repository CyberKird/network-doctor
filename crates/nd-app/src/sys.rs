//! Small questions to the operating system that GPUI does not answer.

#[cfg(windows)]
mod imp {
    use windows::Win32::{
        Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1},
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
}

pub use imp::*;
