//! The router password, in the care of the system: DPAPI on Windows, Keychain
//! on macOS, the Secret Service on Linux. It never sits on disk readable.

#[cfg(windows)]
pub use windows::*;

#[cfg(unix)]
pub use unix::*;

#[cfg(windows)]
mod windows {
    use std::{ptr::null, slice};

    use base64::{Engine, prelude::BASE64_STANDARD};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };

    fn dpapi(data: &[u8], protect: bool) -> Option<Vec<u8>> {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr().cast_mut() };
        let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        let flags = CRYPTPROTECT_UI_FORBIDDEN;
        unsafe {
            let ok = if protect {
                CryptProtectData(&input, null(), null(), null(), null(), flags, &mut output)
            } else {
                CryptUnprotectData(&input, std::ptr::null_mut(), null(), null(), null(), flags, &mut output)
            };
            if ok == 0 || output.pbData.is_null() {
                return None;
            }
            let result = slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
            LocalFree(output.pbData.cast());
            Some(result)
        }
    }

    /// Returns what to keep in our own file.
    pub fn store(password: &str) -> Option<String> {
        dpapi(password.as_bytes(), true).map(|b| BASE64_STANDARD.encode(b))
    }

    pub fn load(kept: &str) -> Option<String> {
        String::from_utf8(dpapi(&BASE64_STANDARD.decode(kept).ok()?, false)?).ok()
    }

    pub fn delete() {}

    /// The password as Electron's safeStorage wrote it: "v10", a nonce of 12
    /// bytes, then AES-256-GCM. The key is in `Local State`, wrapped by DPAPI.
    pub fn load_electron(kept: &str, local_state: &str) -> Option<String> {
        use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
        let state: serde_json::Value = serde_json::from_str(local_state).ok()?;
        let wrapped = BASE64_STANDARD.decode(state["os_crypt"]["encrypted_key"].as_str()?).ok()?;
        let key = dpapi(wrapped.strip_prefix(b"DPAPI")?, false)?;

        let data = BASE64_STANDARD.decode(kept).ok()?;
        let (nonce, sealed) = data.strip_prefix(b"v10")?.split_at_checked(12)?;
        let mut sealed = sealed.to_vec();
        let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &key).ok()?);
        let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
        let plain = key.open_in_place(nonce, Aad::empty(), &mut sealed).ok()?;
        String::from_utf8(plain.to_vec()).ok()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn comes_back_and_is_not_readable_in_between() {
            let kept = store("parolă, 'cu' \"semne\"").unwrap();
            assert!(!kept.contains("parol"));
            assert_eq!(load(&kept).as_deref(), Some("parolă, 'cu' \"semne\""));
            assert_eq!(load("AAAA"), None);
            assert_eq!(load("not base64!"), None);
        }

        #[test]
        fn reads_what_electron_wrote() {
            use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
            let key = [7u8; 32];
            let mut data = b"router-secret".to_vec();
            LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &key).unwrap())
                .seal_in_place_append_tag(Nonce::assume_unique_for_key([9; 12]), Aad::empty(), &mut data)
                .unwrap();
            let kept = BASE64_STANDARD.encode([b"v10".as_slice(), &[9; 12], &data].concat());
            let wrapped = [b"DPAPI".as_slice(), &dpapi(&key, true).unwrap()].concat();
            let state =
                format!(r#"{{"os_crypt":{{"encrypted_key":"{}"}}}}"#, BASE64_STANDARD.encode(wrapped));
            assert_eq!(load_electron(&kept, &state).as_deref(), Some("router-secret"));
            assert_eq!(load_electron(&kept, "{}"), None);
            assert_eq!(load_electron("djEw", &state), None);
        }
    }
}

#[cfg(unix)]
mod unix {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };

    const SERVICE: &str = "com.cyberkird.networkdoctor";
    const ACCOUNT: &str = "router";
    /// What our own file says when the password is with the system.
    const KEPT: &str = "system";

    fn run(program: &str, args: &[&str], input: &str) -> Option<String> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        child.stdin.take()?.write_all(input.as_bytes()).ok()?;
        let out = child.wait_with_output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_owned())
    }

    /// The password goes in through a pipe: arguments are visible to every process.
    pub fn store(password: &str) -> Option<String> {
        if cfg!(target_os = "macos") {
            let quoted = password.replace('\\', "\\\\").replace('"', "\\\"");
            let command = format!("add-generic-password -U -a {ACCOUNT} -s {SERVICE} -w \"{quoted}\"\n");
            run("security", &["-i"], &command)?;
        } else {
            let label = "--label=Network Doctor";
            run("secret-tool", &["store", label, "service", SERVICE, "account", ACCOUNT], password)?;
        }
        // Neither tool reports every failure.
        (load(KEPT).as_deref() == Some(password)).then(|| KEPT.to_owned())
    }

    pub fn load(_kept: &str) -> Option<String> {
        if cfg!(target_os = "macos") {
            run("security", &["find-generic-password", "-a", ACCOUNT, "-s", SERVICE, "-w"], "")
        } else {
            run("secret-tool", &["lookup", "service", SERVICE, "account", ACCOUNT], "")
        }
        .filter(|p| !p.is_empty())
    }

    pub fn delete() {
        if cfg!(target_os = "macos") {
            run("security", &["delete-generic-password", "-a", ACCOUNT, "-s", SERVICE], "");
        } else {
            run("secret-tool", &["clear", "service", SERVICE, "account", ACCOUNT], "");
        }
    }

    /// Its key is in the keychain under the old app's name; asking for it would
    /// open a prompt out of nowhere at the first start.
    pub fn load_electron(_kept: &str, _local_state: &str) -> Option<String> {
        None
    }
}
