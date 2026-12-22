//! 평문 자격증명 파일과 토큰 폴더의 접근 제한. 암호화가 아니다.
//! Mac은 파일 600·폴더 700, Windows는 현재 사용자·SYSTEM·Administrators만 허용하는 ACL(SecretAcl.cs 규칙).
use std::fs;
#[cfg(unix)]
use std::fs::File;
use std::io;
use std::path::Path;

#[cfg(unix)]
pub fn protect(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = if fs::metadata(path)?.is_dir() {
        0o700
    } else {
        0o600
    };
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

/// 폴더와 그 안의 파일(기존 설정·토큰·백업 포함)을 모두 제한한다.
pub fn protect_tree(dir: &Path) -> io::Result<()> {
    protect(dir)?;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            protect(&entry.path())?;
        }
    }
    Ok(())
}

/// 내용을 쓰기 전에 접근이 제한된 새 파일을 만든다 (평문이 넓은 권한으로 놓이는 순간이 없게).
#[cfg(unix)]
pub fn create_private(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(all(windows, test))]
pub(crate) use acl::{allow_everyone_to_read, is_restricted};
#[cfg(windows)]
pub use acl::{create_private, protect};

/// SecretAcl.cs 규칙: 현재 사용자·SYSTEM·Administrators만 모든 권한, 상속은 끊는다. 폴더는 안의 새 파일·폴더가 같은 규칙을 물려받는다.
#[cfg(windows)]
mod acl {
    use std::ffi::c_void;
    use std::fs::{self, File};
    use std::io;
    use std::os::windows::io::FromRawHandle;
    use std::path::Path;

    use windows::Win32::Foundation::{
        CloseHandle, ERROR_SUCCESS, HANDLE, HLOCAL, LocalFree, WIN32_ERROR,
    };
    use windows::Win32::Security::Authorization::{
        EXPLICIT_ACCESS_W, GRANT_ACCESS, GetNamedSecurityInfoW, SE_FILE_OBJECT, SetEntriesInAclW,
        SetNamedSecurityInfoW, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
    };
    use windows::Win32::Security::{
        ACE_FLAGS, ACE_HEADER, ACL, CreateWellKnownSid, DACL_SECURITY_INFORMATION, EqualSid,
        GetAce, GetTokenInformation, InitializeSecurityDescriptor, NO_INHERITANCE,
        PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SE_DACL_PROTECTED,
        SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR, SUB_CONTAINERS_AND_OBJECTS_INHERIT,
        SetSecurityDescriptorControl, SetSecurityDescriptorDacl, TOKEN_QUERY, TOKEN_USER,
        TokenUser, WELL_KNOWN_SID_TYPE, WinBuiltinAdministratorsSid, WinLocalSystemSid,
    };
    use windows::Win32::Storage::FileSystem::{
        CREATE_NEW, CreateFileW, FILE_ALL_ACCESS, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_WRITE,
        FILE_SHARE_NONE,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::core::{HSTRING, PWSTR};

    const ACCESS_ALLOWED: u8 = 0;
    const ACCESS_DENIED: u8 = 1;

    fn check(error: WIN32_ERROR) -> io::Result<()> {
        if error == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(error.0 as i32))
        }
    }

    fn wide(path: &Path) -> HSTRING {
        HSTRING::from(path.as_os_str())
    }

    /// SID 버퍼. TOKEN_USER·SID는 포인터 정렬이 필요해 u64로 잡는다
    struct Sid {
        buffer: Vec<u64>,
        /// 버퍼가 TOKEN_USER(안에 SID 포인터)인가, SID 자체인가
        token_user: bool,
    }

    impl Sid {
        fn psid(&self) -> PSID {
            if self.token_user {
                unsafe { (*(self.buffer.as_ptr() as *const TOKEN_USER)).User.Sid }
            } else {
                PSID(self.buffer.as_ptr() as *mut c_void)
            }
        }

        fn current_user() -> io::Result<Sid> {
            let mut token = HANDLE::default();
            unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }?;
            let mut size = 0u32;
            let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut size) };
            let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
            let read = unsafe {
                GetTokenInformation(
                    token,
                    TokenUser,
                    Some(buffer.as_mut_ptr().cast()),
                    size,
                    &mut size,
                )
            };
            unsafe {
                let _ = CloseHandle(token);
            }
            read?;
            Ok(Sid {
                buffer,
                token_user: true,
            })
        }

        pub(super) fn well_known(kind: WELL_KNOWN_SID_TYPE) -> io::Result<Sid> {
            let mut buffer = vec![0u64; 16]; // SECURITY_MAX_SID_SIZE(68바이트)보다 크다
            let mut size = (buffer.len() * 8) as u32;
            unsafe {
                CreateWellKnownSid(
                    kind,
                    None,
                    Some(PSID(buffer.as_mut_ptr().cast())),
                    &mut size,
                )
            }?;
            Ok(Sid {
                buffer,
                token_user: false,
            })
        }
    }

    fn allowed() -> io::Result<[Sid; 3]> {
        Ok([
            Sid::current_user()?,
            Sid::well_known(WinLocalSystemSid)?,
            Sid::well_known(WinBuiltinAdministratorsSid)?,
        ])
    }

    /// SetEntriesInAclW가 만든 ACL. LocalFree로 놓는다
    pub(super) struct OwnedAcl(*mut ACL);

    impl Drop for OwnedAcl {
        fn drop(&mut self) {
            unsafe {
                LocalFree(Some(HLOCAL(self.0.cast())));
            }
        }
    }

    pub(super) fn grant(
        sids: &[PSID],
        rights: u32,
        inheritance: ACE_FLAGS,
        old: Option<*const ACL>,
    ) -> io::Result<OwnedAcl> {
        let entries: Vec<EXPLICIT_ACCESS_W> = sids
            .iter()
            .map(|sid| EXPLICIT_ACCESS_W {
                grfAccessPermissions: rights,
                grfAccessMode: GRANT_ACCESS,
                grfInheritance: inheritance,
                Trustee: TRUSTEE_W {
                    TrusteeForm: TRUSTEE_IS_SID,
                    TrusteeType: TRUSTEE_IS_UNKNOWN,
                    ptstrName: PWSTR(sid.0.cast()),
                    ..Default::default()
                },
            })
            .collect();
        let mut acl: *mut ACL = std::ptr::null_mut();
        check(unsafe { SetEntriesInAclW(Some(&entries), old, &mut acl) })?;
        Ok(OwnedAcl(acl))
    }

    fn restricted_acl(directory: bool) -> io::Result<OwnedAcl> {
        let sids = allowed()?;
        let inheritance = if directory {
            SUB_CONTAINERS_AND_OBJECTS_INHERIT
        } else {
            NO_INHERITANCE
        };
        grant(
            &sids.iter().map(Sid::psid).collect::<Vec<_>>(),
            FILE_ALL_ACCESS.0,
            inheritance,
            None,
        )
    }

    /// DACL을 읽어 넘겨준다. 보안 서술자는 끝나면 놓는다
    fn with_dacl<R>(path: &Path, read: impl FnOnce(*mut ACL) -> io::Result<R>) -> io::Result<R> {
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        check(unsafe {
            GetNamedSecurityInfoW(
                &wide(path),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(&mut dacl),
                None,
                &mut descriptor,
            )
        })?;
        let result = read(dacl);
        unsafe {
            LocalFree(Some(HLOCAL(descriptor.0)));
        }
        result
    }

    /// 허용 규칙이 모두 현재 사용자·SYSTEM·Administrators 것이면 true. 거부 규칙은 상관없다.
    pub fn is_restricted(path: &Path) -> io::Result<bool> {
        let sids = allowed()?;
        with_dacl(path, |dacl| {
            if dacl.is_null() {
                return Ok(false); // DACL이 없으면 누구나 접근한다
            }
            for index in 0..unsafe { (*dacl).AceCount } {
                let mut ace: *mut c_void = std::ptr::null_mut();
                unsafe { GetAce(dacl, index as u32, &mut ace) }?;
                let kind = unsafe { (*(ace as *const ACE_HEADER)).AceType };
                if kind == ACCESS_DENIED {
                    continue;
                }
                if kind != ACCESS_ALLOWED {
                    return Ok(false); // 모르는 종류의 허용 규칙: 다시 제한한다
                }
                // ACCESS_ALLOWED_ACE: 머리(4바이트)와 권한(4바이트) 뒤에 SID가 온다
                let sid = PSID(unsafe { (ace as *mut u8).add(8) }.cast());
                if !sids
                    .iter()
                    .any(|allowed| unsafe { EqualSid(sid, allowed.psid()) }.is_ok())
                {
                    return Ok(false);
                }
            }
            Ok(true)
        })
    }

    /// 파일은 이미 충분히 제한돼 있으면(프로필 상속 ACL) 그대로 둔다. 폴더는 늘 명시적 상속 규칙을 둔다:
    /// 덕분에 나중에 임시 파일로 교체되는 토큰도 같은 권한을 받는다.
    pub fn protect(path: &Path) -> io::Result<()> {
        let directory = fs::metadata(path)?.is_dir();
        if !directory && is_restricted(path)? {
            return Ok(());
        }
        let acl = restricted_acl(directory)?;
        check(unsafe {
            SetNamedSecurityInfoW(
                &wide(path),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(acl.0),
                None,
            )
        })?;
        if !is_restricted(path)? {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("접근 권한을 제한하지 못했습니다: {}", path.display()),
            ));
        }
        Ok(())
    }

    /// 만들 때부터 제한된 보안 서술자를 준다: 내용이 넓은 권한으로 놓이는 순간이 없다.
    pub fn create_private(path: &Path) -> io::Result<File> {
        let acl = restricted_acl(false)?;
        let mut descriptor = SECURITY_DESCRIPTOR::default();
        let pointer = PSECURITY_DESCRIPTOR((&mut descriptor as *mut SECURITY_DESCRIPTOR).cast());
        unsafe {
            InitializeSecurityDescriptor(pointer, 1)?; // SECURITY_DESCRIPTOR_REVISION
            SetSecurityDescriptorDacl(pointer, true, Some(acl.0), false)?;
            SetSecurityDescriptorControl(pointer, SE_DACL_PROTECTED, SE_DACL_PROTECTED)?;
        }
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: pointer.0,
            bInheritHandle: false.into(),
        };
        let handle = unsafe {
            CreateFileW(
                &wide(path),
                FILE_GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                Some(&attributes),
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }?;
        Ok(unsafe { File::from_raw_handle(handle.0) })
    }

    /// 테스트: 프로필 ACL이 넓은 PC를 흉내 낸다(Everyone 읽기, 폴더면 새 파일도 물려받는다)
    #[cfg(test)]
    pub fn allow_everyone_to_read(path: &Path) {
        use windows::Win32::Foundation::GENERIC_READ;
        use windows::Win32::Security::WinWorldSid;
        let directory = path.is_dir();
        let everyone = Sid::well_known(WinWorldSid).unwrap();
        let inheritance = if directory {
            SUB_CONTAINERS_AND_OBJECTS_INHERIT
        } else {
            NO_INHERITANCE
        };
        with_dacl(path, |old| {
            let acl = grant(&[everyone.psid()], GENERIC_READ.0, inheritance, Some(old))?;
            check(unsafe {
                SetNamedSecurityInfoW(
                    &wide(path),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    None,
                    None,
                    Some(acl.0),
                    None,
                )
            })
        })
        .unwrap();
    }
}

#[cfg(all(windows, test))]
mod windows_tests {
    use super::*;

    #[test]
    fn secret_temp_file_is_restricted_before_any_content() {
        let root = tempfile::tempdir().unwrap();
        allow_everyone_to_read(root.path());
        let temp = root.path().join(".garmin-box.env.tmp");
        drop(create_private(&temp).unwrap());
        assert_eq!(fs::metadata(&temp).unwrap().len(), 0);
        assert!(is_restricted(&temp).unwrap());
    }

    #[test]
    fn secret_file_and_backup_are_restricted_under_broad_parent() {
        let root = tempfile::tempdir().unwrap();
        allow_everyone_to_read(root.path());
        let path = root.path().join(".garmin-box.env");
        fs::write(&path, "SUPA_DSN=old\n").unwrap(); // 넓은 권한을 물려받은 기존 파일 → 백업이 된다
        crate::config_files::atomic_write(&path, "SUPA_DSN=new\n").unwrap();
        assert!(is_restricted(&path).unwrap());
        assert!(is_restricted(&root.path().join(".garmin-box.env.bak")).unwrap());
        let fresh = root.path().join("new.json");
        crate::config_files::atomic_write(&fresh, "{}").unwrap(); // 기존 파일이 없으면 보호된 임시 파일을 그대로 옮긴다
        assert!(is_restricted(&fresh).unwrap());
    }

    #[test]
    fn broad_folder_access_is_replaced_and_replaced_tokens_inherit() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join(".GarminDb");
        fs::create_dir(&dir).unwrap();
        allow_everyone_to_read(&dir);
        protect_tree(&dir).unwrap();
        let token = dir.join("garmin_tokens.json");
        fs::write(dir.join("garmin_tokens.json.tmp"), "{}").unwrap();
        fs::rename(dir.join("garmin_tokens.json.tmp"), &token).unwrap(); // garminconnect의 임시 파일 교체 흉내
        assert!(is_restricted(&dir).unwrap());
        assert!(is_restricted(&token).unwrap());
    }

    #[test]
    fn explicit_broad_access_on_existing_file_is_removed() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("GarminConnectConfig.json.bak");
        fs::write(&file, "{}").unwrap();
        allow_everyone_to_read(&file);
        assert!(!is_restricted(&file).unwrap());
        protect_tree(root.path()).unwrap();
        assert!(is_restricted(&file).unwrap());
    }
}
