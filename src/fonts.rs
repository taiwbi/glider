use std::ffi::c_int;
use std::ffi::c_void;
use std::ffi::CString;

use anyhow::ensure;
use anyhow::Result;

use crate::config;

#[link(name = "fontconfig")]
extern "C" {
    fn FcConfigGetCurrent() -> *mut c_void;
    fn FcConfigBuildFonts(config: *mut c_void) -> c_int;
    fn FcConfigAppFontAddFile(config: *mut c_void, file: *const u8) -> c_int;
    fn FcConfigParseAndLoadFromMemory(
        config: *mut c_void,
        buffer: *const u8,
        complain: c_int,
    ) -> c_int;
}

pub(crate) fn init() -> Result<()> {
    let font_path = CString::new(format!(
        "{}/fonts/Vazirmatn-Variable.ttf",
        config::PKGDATADIR
    ))?;
    let rules = concat!(include_str!("../data/fonts/fonts.conf"), "\0");

    // Configure the process font set before GTK creates any Pango font maps.
    // The current config is borrowed from Fontconfig and must not be destroyed.
    unsafe {
        let config = FcConfigGetCurrent();
        ensure!(!config.is_null(), "Could not initialize Fontconfig");
        ensure!(
            FcConfigParseAndLoadFromMemory(config, rules.as_ptr(), 1) != 0,
            "Could not configure Vazirmatn fallback"
        );
        ensure!(
            FcConfigBuildFonts(config) != 0,
            "Could not rebuild the process font database"
        );
        ensure!(
            FcConfigAppFontAddFile(config, font_path.as_ptr().cast()) != 0,
            "Could not load bundled Vazirmatn font"
        );
    }

    Ok(())
}
