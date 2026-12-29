//! Windows CNG encrypts each snapshot with a fresh AES-GCM key. DPAPI only
//! wraps that small key for the current user, never a machine-wide secret.
//! No plaintext, document contents or search terms are written to disk.
use std::ptr;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::*;

const MAGIC: &[u8; 8] = b"SMNAMES1";
const ENTROPY: &[u8] = b"Smooth local filename index v1";
const KEY: usize = 32;
const NONCE: usize = 12;
const TAG: usize = 16;

struct Secret([u8; KEY]);
impl Drop for Secret {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

fn wipe(bytes: &mut [u8]) {
    for byte in bytes {
        unsafe { ptr::write_volatile(byte, 0) };
    }
}

// DPAPI returns a LocalAlloc allocation on success.
fn wrap(input: &[u8], protect: bool) -> Option<Vec<u8>> {
    let blob = |s: &[u8]| CRYPT_INTEGER_BLOB { cbData: s.len() as u32, pbData: s.as_ptr().cast_mut() };
    let entropy = blob(ENTROPY);
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        if protect {
            CryptProtectData(&blob(input), PCWSTR::null(), Some(&entropy), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output).ok()?;
        } else {
            CryptUnprotectData(&blob(input), None, Some(&entropy), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output).ok()?;
        }
        if output.pbData.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let copy = bytes.to_vec();
        if !protect {
            wipe(bytes);
        }
        let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
        Some(copy)
    }
}

fn crypt(secret: &Secret, nonce: &mut [u8; NONCE], tag: &mut [u8; TAG], input: &[u8], output: &mut [u8], encrypt: bool) -> Option<()> {
    if input.is_empty() || input.len() != output.len() || input.len() > u32::MAX as usize {
        return None;
    }
    let mut key = BCRYPT_KEY_HANDLE::default();
    let mut info = BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
        cbSize: size_of::<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO>() as u32,
        dwInfoVersion: BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION,
        pbNonce: nonce.as_mut_ptr(),
        cbNonce: nonce.len() as u32,
        pbTag: tag.as_mut_ptr(),
        cbTag: tag.len() as u32,
        pbAuthData: MAGIC.as_ptr().cast_mut(),
        cbAuthData: MAGIC.len() as u32,
        ..Default::default()
    };
    let mut n = 0;
    unsafe {
        BCryptGenerateSymmetricKey(BCRYPT_AES_GCM_ALG_HANDLE, &mut key, None, &secret.0, 0).ok().ok()?;
        let transform = if encrypt { BCryptEncrypt } else { BCryptDecrypt };
        let result = transform(key, Some(input), Some(ptr::from_mut(&mut info).cast()), None, Some(output), &mut n, BCRYPT_FLAGS(0));
        let _ = BCryptDestroyKey(key);
        result.ok().ok()?;
    }
    (n as usize == input.len()).then_some(())
}

pub(super) fn seal(data: &[u8]) -> Option<Vec<u8>> {
    let mut key = Secret([0; KEY]);
    let mut nonce = [0; NONCE];
    let mut tag = [0; TAG];
    unsafe {
        BCryptGenRandom(None, &mut key.0, BCRYPT_USE_SYSTEM_PREFERRED_RNG).ok().ok()?;
        BCryptGenRandom(None, &mut nonce, BCRYPT_USE_SYSTEM_PREFERRED_RNG).ok().ok()?;
    }
    let wrapped = wrap(&key.0, true)?;
    let n = u16::try_from(wrapped.len()).ok()?;
    let header = MAGIC.len() + 2 + wrapped.len() + NONCE + TAG;
    let mut out = Vec::with_capacity(header + data.len());
    out.extend(MAGIC);
    out.extend(n.to_le_bytes());
    out.extend(wrapped);
    out.extend(nonce);
    out.resize(header + data.len(), 0);
    crypt(&key, &mut nonce, &mut tag, data, &mut out[header..], true)?;
    out[header - TAG..header].copy_from_slice(&tag);
    Some(out)
}

pub(super) fn open(data: &[u8]) -> Option<Vec<u8>> {
    let mut input = data.strip_prefix(MAGIC)?;
    let n = u16::from_le_bytes(input.split_off(..2)?.try_into().ok()?) as usize;
    let wrapped = input.split_off(..n)?;
    let mut nonce = input.split_off(..NONCE)?.try_into().ok()?;
    let mut tag = input.split_off(..TAG)?.try_into().ok()?;
    let mut raw = wrap(wrapped, false)?;
    let mut key = Secret([0; KEY]);
    if raw.len() == KEY {
        key.0.copy_from_slice(&raw);
    }
    wipe(&mut raw);
    if raw.len() != KEY {
        return None;
    }
    let mut out = vec![0; input.len()];
    crypt(&key, &mut nonce, &mut tag, input, &mut out, false)?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshots_are_account_protected_and_authenticated() {
        let sample = "示例文件名-only-for-test.txt".as_bytes();
        let data = seal(sample).unwrap();
        assert_ne!(data, seal(sample).unwrap());
        assert_eq!(open(&data).unwrap(), sample);
        assert!(!data.windows(sample.len()).any(|w| w == sample));
        for end in [0, 8, 9, 14, data.len() - 1] {
            assert!(open(&data[..end]).is_none());
        }
        for at in [0, 12, data.len() - 1, data.len() - sample.len() - 1] {
            let mut bad = data.clone();
            bad[at] ^= 1;
            assert!(open(&bad).is_none());
        }
    }
}
