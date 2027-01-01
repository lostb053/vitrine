//! Keeps the API keys encrypted in the library with Windows' own data protection, so only the same Windows account can read them.
use anyhow::{Context, Result};
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::core::PCWSTR;

/// What an encrypted value starts with. Anything else is from an older version and still readable.
const MARK: &str = "dpapi:";

/// Whether a setting is one to encrypt.
pub fn is(k: &str) -> bool {
    k == "tmdb_key" || crate::online::arr::is_key(k)
}
pub fn sealed(v: &str) -> bool {
    v.starts_with(MARK)
}

fn blob(b: &[u8]) -> Result<CRYPT_INTEGER_BLOB> {
    Ok(CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(b.len())?,
        pbData: b.as_ptr().cast_mut(),
    })
}
/// Copies what Windows handed out and gives the memory back.
fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    if out.pbData.is_null() {
        return vec![];
    }
    unsafe {
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(out.pbData.cast())));
        v
    }
}
pub fn seal(plain: &str) -> Result<String> {
    if plain.is_empty() {
        return Ok(plain.into());
    }
    let from = blob(plain.as_bytes())?;
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(
            &from,
            PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
    }
    .context("Windows could not encrypt the key")?;
    Ok(take(out)
        .iter()
        .fold(MARK.to_string(), |s, b| s + &format!("{b:02x}")))
}
/// The value itself, or nothing if another account or PC encrypted it.
pub fn open(stored: &str) -> Option<String> {
    let Some(hex) = stored.strip_prefix(MARK) else {
        return Some(stored.into());
    };
    let bytes = hex
        .as_bytes()
        .chunks(2)
        .map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    let from = blob(&bytes).ok()?;
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(
            &from,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
    }
    .ok()?;
    String::from_utf8(take(out)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn there_and_back() {
        let s = seal("a key").unwrap();
        assert!(sealed(&s) && !s.contains("a key"));
        assert_eq!(open(&s).as_deref(), Some("a key"));
        assert_eq!(
            (
                open("from before").as_deref(),
                seal("").unwrap().as_str(),
                open("").as_deref()
            ),
            (Some("from before"), "", Some(""))
        );
        for bad in ["dpapi:", "dpapi:00ff", "dpapi:xyz", "dpapi:0"] {
            assert_eq!(open(bad), None, "{bad}");
        }
        assert!(is("tmdb_key") && is("sonarr2_key") && !is("sonarr_url") && !is("threshold"));
    }
}
