use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

use protocol::Secret;
use uuid::Uuid;

// Longer than any key or token, so a pasted file is refused rather than kept.
pub(crate) const MAX_SECRET: usize = 64 * 1024;

// The values users gave their agents, each in a file only this user account can read.
#[derive(Clone, Debug)]
pub(crate) struct Secrets {
    dir: PathBuf,
}

// One stored value; dropping it deletes the file.
#[derive(Debug)]
pub(crate) struct SecretFile(PathBuf);

impl SecretFile {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for SecretFile {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_file(&self.0)
            && error.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!(%error, "couldn't delete a secret; it goes when the host starts again");
        }
    }
}

impl Secrets {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    // Deletes what an earlier host left behind.
    pub fn clear(&self) -> io::Result<()> {
        match fs::remove_dir_all(&self.dir) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    pub fn is_inside(&self, folder: &Path) -> bool {
        let Ok(folder) = folder.canonicalize() else {
            return self.dir.starts_with(folder);
        };
        // The folder itself is only made for the first secret.
        (self.dir.ancestors())
            .find_map(|dir| dir.canonicalize().ok())
            .is_some_and(|dir| dir.starts_with(folder))
    }

    // The folder is closed to others before anything is written into it.
    pub fn store(&self, secret: &Secret) -> io::Result<SecretFile> {
        private::make_dir(&self.dir)?;
        let path = self.dir.join(Uuid::now_v7().to_string());
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut open = options.open(&path)?;
        let file = SecretFile(path);
        open.write_all(secret.0.as_bytes())?;
        Ok(file)
    }
}

#[cfg(unix)]
mod private {
    use std::{
        fs::{self, DirBuilder, Permissions},
        io,
        os::unix::fs::{DirBuilderExt, PermissionsExt},
        path::Path,
    };

    pub fn make_dir(dir: &Path) -> io::Result<()> {
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        fs::set_permissions(dir, Permissions::from_mode(0o700))
    }
}

#[cfg(windows)]
mod private {
    use std::{fs, io, os::windows::ffi::OsStrExt, path::Path, ptr};

    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE, LocalFree},
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                SDDL_REVISION_1,
            },
            DACL_SECURITY_INFORMATION, GetTokenInformation, PROTECTED_DACL_SECURITY_INFORMATION,
            PSECURITY_DESCRIPTOR, SetFileSecurityW, TOKEN_QUERY, TOKEN_USER, TokenUser,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };

    // Replaces the whole access list with this user, inherited by the files in it: the profile
    // folder's own lets others in (administrators, Codex's sandbox account).
    pub fn make_dir(dir: &Path) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        let sddl: Vec<u16> = format!("D:P(A;OICI;FA;;;{})\0", user_sid()?)
            .encode_utf16()
            .collect();
        let path: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        // SAFETY: both strings end in a null and outlive the calls; the descriptor is freed
        // once, after its last use.
        unsafe {
            check(ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                ptr::null_mut(),
            ))?;
            let set = check(SetFileSecurityW(
                path.as_ptr(),
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                descriptor,
            ));
            LocalFree(descriptor);
            set
        }
    }

    pub fn user_sid() -> io::Result<String> {
        // SAFETY: the buffer is the size Windows asked for and aligned for `TOKEN_USER`, whose
        // SID points into it; the handle and the string are freed once, after their last use.
        unsafe {
            let mut token: HANDLE = ptr::null_mut();
            check(OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_QUERY,
                &mut token,
            ))?;
            let mut size = 0;
            GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut size);
            let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
            let read = check(GetTokenInformation(
                token,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                size,
                &mut size,
            ));
            CloseHandle(token);
            read?;
            let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
            let mut text: *mut u16 = ptr::null_mut();
            check(ConvertSidToStringSidW(user.User.Sid, &mut text))?;
            let length = (0..).take_while(|i| *text.add(*i) != 0).count();
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
            LocalFree(text.cast());
            Ok(sid)
        }
    }

    fn check(result: i32) -> io::Result<()> {
        if result == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret() -> Secret {
        Secret("sk_test_1".into())
    }

    #[test]
    fn a_secret_lives_as_long_as_its_file_is_held() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = Secrets::new(dir.path().join("secrets"));
        let file = secrets.store(&secret()).unwrap();
        let other = secrets.store(&secret()).unwrap();
        let path = file.path().to_owned();
        assert_eq!(fs::read_to_string(&path).unwrap(), "sk_test_1");
        drop(file);
        assert!(!path.exists());
        assert!(other.path().exists());
    }

    #[test]
    fn clearing_deletes_what_was_left_behind() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = Secrets::new(dir.path().join("secrets"));
        secrets.clear().unwrap();
        std::mem::forget(secrets.store(&secret()).unwrap());
        secrets.clear().unwrap();
        assert!(!secrets.dir.exists());
        secrets.store(&secret()).unwrap();
    }

    #[test]
    fn knows_when_it_would_be_in_a_project() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        fs::create_dir(&project).unwrap();
        let secrets = Secrets::new(dir.path().join("secrets"));
        assert!(!secrets.is_inside(&project));
        assert!(secrets.is_inside(dir.path()));
        assert!(Secrets::new(project.join("data").join("secrets")).is_inside(&project));
    }

    #[cfg(unix)]
    #[test]
    fn only_this_user_can_read_it() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let secrets = Secrets::new(dir.path().join("secrets"));
        let file = secrets.store(&secret()).unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&secrets.dir), 0o700);
        assert_eq!(mode(file.path()), 0o600);
    }

    #[cfg(windows)]
    #[test]
    fn only_this_user_can_read_it() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = Secrets::new(dir.path().join("secrets"));
        let file = secrets.store(&secret()).unwrap();
        let script = "(Get-Acl -LiteralPath $env:KUNE_PATH).Access | ForEach-Object { \
             $_.IdentityReference.Translate([Security.Principal.SecurityIdentifier]).Value }";
        for path in [&secrets.dir, file.path()] {
            let output = std::process::Command::new("powershell")
                .args(["-NoProfile", "-Command", script])
                .env("KUNE_PATH", path)
                .env_remove("PSModulePath")
                .output()
                .unwrap();
            let sids = String::from_utf8(output.stdout).unwrap();
            let sids: Vec<&str> = sids.lines().map(str::trim).collect();
            assert_eq!(sids, [private::user_sid().unwrap()], "{path:?}");
        }
    }
}
