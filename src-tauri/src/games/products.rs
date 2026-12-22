//! Some portable clients use generic file names and have no uninstall record.
//! Read just ProductName and FileDescription, once per running image. Product
//! labels are discovery hints only and are never trusted to start a program.
use super::library::{client_name, local};
use std::{collections::HashMap, path::Path, ptr::null_mut};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn field<'a>(data: &'a [u32], key: &str, bytes: bool) -> Option<&'a [u16]> {
    let mut ptr = null_mut();
    let mut length = 0;
    // SAFETY: the query is NUL terminated. The borrowed result must be
    // aligned and totally contained in the initialized resource buffer.
    unsafe {
        if VerQueryValueW(
            data.as_ptr().cast(),
            wide(key).as_ptr(),
            &mut ptr,
            &mut length,
        ) == 0
            || ptr.is_null()
        {
            return None;
        }
        let ptr = ptr.cast::<u16>();
        let units = if bytes { length / 2 } else { length } as usize;
        let offset = ptr.addr().checked_sub(data.as_ptr().addr())?;
        if !ptr.is_aligned()
            || offset.checked_add(units.checked_mul(2)?)? > std::mem::size_of_val(data)
        {
            return None;
        }
        Some(std::slice::from_raw_parts(ptr, units))
    }
}
fn descriptions(path: &str) -> Option<Vec<String>> {
    if !local(Path::new(path)) {
        return None;
    }
    let path = wide(path);
    // SAFETY: a local absolute path and an adequately sized aligned buffer
    // are kept alive for both calls. These APIs do not run the application.
    let data = unsafe {
        let size = GetFileVersionInfoSizeW(path.as_ptr(), null_mut());
        if !(1..=1_048_576).contains(&size) {
            return None;
        }
        let mut data = vec![0u32; size.div_ceil(4) as usize];
        if GetFileVersionInfoW(path.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
            return None;
        }
        data
    };
    let mut labels = Vec::new();
    for language in field(&data, r"\VarFileInfo\Translation", true)?
        .as_chunks::<2>()
        .0
        .iter()
        .take(8)
    {
        for key in ["ProductName", "FileDescription"] {
            let q = format!(
                r"\StringFileInfo\{:04x}{:04x}\{}",
                language[0], language[1], key
            );
            if let Some(text) = field(&data, &q, false).filter(|v| v.len() <= 160) {
                if let Ok(text) = String::from_utf16(text) {
                    let label = text.trim_end_matches('\0').trim();
                    if !label.is_empty() {
                        labels.push(label.to_owned())
                    }
                }
            }
        }
    }
    Some(labels)
}

#[derive(Default)]
pub(super) struct ProductCache {
    entries: HashMap<String, (u64, Option<String>)>,
    generation: u64,
    remaining: usize,
    system: String,
}
impl ProductCache {
    pub(super) fn begin(&mut self) {
        self.entries.retain(|_, (last, _)| *last == self.generation);
        self.generation += 1;
        self.remaining = 24;
        self.system = std::env::var("SystemRoot")
            .unwrap_or_else(|_| r"C:\Windows".into())
            .to_lowercase();
    }
    pub(super) fn detect(&mut self, app: &str) -> Option<String> {
        if let Some((generation, title)) = self.entries.get_mut(app) {
            *generation = self.generation;
            return title.clone();
        }
        if self.remaining == 0
            || !Path::new(app).is_absolute()
            || !app.to_lowercase().ends_with(".exe")
            || Path::new(&app.to_lowercase()).starts_with(&self.system)
        {
            return None;
        }
        self.remaining -= 1;
        let result =
            descriptions(app).and_then(|names| names.iter().find_map(|s| client_name(app, s)));
        self.entries
            .insert(app.to_owned(), (self.generation, result.clone()));
        result
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_localized_product_resources_and_expires_closed_processes() {
        let file = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join(r"System32\kernel32.dll");
        let path = file.to_str().unwrap();
        let text = descriptions(path).unwrap();
        assert!(!text.is_empty());
        assert!(text.iter().all(|s| !s.contains('\0')));
        let mut cache = ProductCache::default();
        cache.begin();
        let exe = std::env::current_exe().unwrap();
        let exe = exe.to_str().unwrap();
        assert_eq!(cache.detect(exe), None);
        assert_eq!(cache.detect(exe), None);
        assert_eq!(cache.remaining, 23);
        cache.begin();
        assert_eq!(cache.entries.len(), 1);
        cache.begin();
        assert!(cache.entries.is_empty());
    }
}
