use std::{
    ffi::{OsStr, OsString},
    fs::{File, OpenOptions},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr,
    time::SystemTime,
};

use windows_sys::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            NtCreateFile, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN,
            FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT,
        },
    },
    Win32::{
        Foundation::{OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, UNICODE_STRING},
        Storage::FileSystem::{
            GetDriveTypeW, GetFileInformationByHandle, GetFileType, GetFinalPathNameByHandleW,
            BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_GENERIC_READ, FILE_SHARE_READ, FILE_TYPE_DISK, VOLUME_NAME_GUID,
        },
        System::{Com::CoTaskMemFree, IO::IO_STATUS_BLOCK},
        UI::Shell::{
            FOLDERID_LocalAppData, FOLDERID_RoamingAppData, SHGetKnownFolderPath,
            KF_FLAG_DONT_VERIFY,
        },
    },
};

use super::decode::{read_bounded, MAX_INPUT};

pub(super) struct RelativeHint<'a> {
    server: &'a str,
    filename: &'a str,
}

impl<'a> RelativeHint<'a> {
    pub(super) fn parse(path: &'a str, is_self: bool) -> Option<Self> {
        let mut parts = path.split('\\');
        let server = parts.next()?;
        if server.len() != 40
            || !server
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'='))
            || parts.next()? != "clients"
        {
            return None;
        }
        let filename = parts.next()?;
        let suffix = filename.strip_prefix("avatar_")?;
        ((suffix.len() == 40 || (is_self && suffix.is_empty()))
            && suffix.bytes().all(|b| (b'a'..=b'p').contains(&b))
            && parts.next().is_none())
        .then_some(Self { server, filename })
    }
}

pub(super) fn ts3_root() -> Option<PathBuf> {
    known_root(false)
}
#[cfg(not(test))]
pub(super) fn ts6_root() -> Option<PathBuf> {
    known_root(true)
}
fn known_root(ts6: bool) -> Option<PathBuf> {
    let mut value = ptr::null_mut();
    // DONT_VERIFY avoids touching the configured location before it passes local-drive checks.
    let result = unsafe {
        SHGetKnownFolderPath(
            if ts6 {
                &FOLDERID_LocalAppData
            } else {
                &FOLDERID_RoamingAppData
            },
            KF_FLAG_DONT_VERIFY as u32,
            ptr::null_mut(),
            &mut value,
        )
    };
    let root = if result >= 0 && !value.is_null() {
        // SAFETY: on success the shell returns a NUL-terminated UTF-16 buffer.
        let len = (0..)
            .take_while(|offset| unsafe { *value.add(*offset) } != 0)
            .count();
        let path = OsString::from_wide(unsafe { std::slice::from_raw_parts(value, len) });
        Some(PathBuf::from(path).join(if ts6 {
            "TeamSpeak/Cache/Default"
        } else {
            "TS3Client/cache"
        }))
    } else {
        None
    };
    unsafe { CoTaskMemFree(value.cast()) };
    root
}

fn plain_disk_object(file: &File) -> Option<()> {
    let metadata = file.metadata().ok()?;
    (metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
        && unsafe { GetFileType(file.as_raw_handle()) } == FILE_TYPE_DISK)
        .then_some(())
}

fn open_child(parent: &File, component: &OsStr, directory: bool) -> Option<File> {
    let mut wide: Vec<u16> = component.encode_wide().collect();
    if wide.is_empty()
        || wide.len() > 255
        || wide
            .iter()
            .any(|&c| c < 32 || b"\\/:".iter().any(|&separator| c == u16::from(separator)))
        || wide
            .last()
            .is_some_and(|&c| c == u16::from(b'.') || c == u16::from(b' '))
    {
        return None;
    }
    let length = (wide.len() * 2) as u16;
    let mut name = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: wide.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: std::mem::size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &mut name,
        Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        SecurityDescriptor: ptr::null_mut(),
        SecurityQualityOfService: ptr::null_mut(),
    };
    let mut file = ptr::null_mut();
    let mut status = IO_STATUS_BLOCK::default();
    let kind = if directory {
        FILE_DIRECTORY_FILE
    } else {
        FILE_NON_DIRECTORY_FILE
    };
    // SAFETY: buffers and the parent handle outlive this synchronous, single-component open.
    let result = unsafe {
        NtCreateFile(
            &mut file,
            FILE_GENERIC_READ,
            &attributes,
            &mut status,
            ptr::null(),
            0,
            FILE_SHARE_READ,
            FILE_OPEN,
            kind | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            ptr::null(),
            0,
        )
    };
    if result < 0 || file.is_null() {
        return None;
    }
    // SAFETY: this successful call returns an owned file handle.
    let file = unsafe { File::from_raw_handle(file) };
    plain_disk_object(&file)?;
    Some(file)
}

fn open_root(root: &Path) -> Option<Vec<File>> {
    let mut parts = root.components();
    let Component::Prefix(prefix) = parts.next()? else {
        return None;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return None;
    };
    if parts.next()? != Component::RootDir {
        return None;
    }
    let drive = format!("{}:\\", char::from(letter));
    let drive_wide: Vec<_> = drive.encode_utf16().chain([0]).collect();
    const DRIVE_FIXED: u32 = 3;
    if unsafe { GetDriveTypeW(drive_wide.as_ptr()) } != DRIVE_FIXED {
        return None;
    }
    let volume = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(drive)
        .ok()?;
    plain_disk_object(&volume)?;
    // Reject substituted drive roots and require a local volume root.
    let mut name = [0_u16; 64];
    let size = unsafe {
        GetFinalPathNameByHandleW(
            volume.as_raw_handle(),
            name.as_mut_ptr(),
            name.len() as u32,
            VOLUME_NAME_GUID,
        )
    } as usize;
    let volume_name = String::from_utf16(name.get(..size)?).ok()?;
    if !volume_name.starts_with(r"\\?\Volume{")
        || !volume_name.ends_with("}\\")
        || volume_name.len() != 49
    {
        return None;
    }

    // Keep the chain open without delete sharing through the entire read.
    let mut chain = vec![volume];
    for part in parts {
        let Component::Normal(name) = part else {
            return None;
        };
        let child = open_child(chain.last()?, name, true)?;
        chain.push(child);
    }
    Some(chain)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FileStamp {
    volume: u32,
    index: u64,
    length: u64,
    modified: SystemTime,
}

fn stamp(file: &File) -> Option<FileStamp> {
    let metadata = file.metadata().ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: info is writable and file remains open through the call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || !metadata.is_file()
        || metadata.len() > MAX_INPUT as u64
        || info.nNumberOfLinks != 1
    {
        return None;
    }
    Some(FileStamp {
        volume: info.dwVolumeSerialNumber,
        index: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        length: metadata.len(),
        modified: metadata.modified().ok()?,
    })
}

pub(super) fn read_hint(root: &Path, hint: &RelativeHint<'_>) -> Option<(Vec<u8>, FileStamp)> {
    let chain = open_root(root)?;
    let server = open_child(chain.last()?, OsStr::new(hint.server), true)?;
    let clients = open_child(&server, OsStr::new("clients"), true)?;
    let file = open_child(&clients, OsStr::new(hint.filename), false)?;
    read_file(file)
}
fn read_file(file: File) -> Option<(Vec<u8>, FileStamp)> {
    let before = stamp(&file)?;
    let bytes = read_bounded(&file)?;
    (bytes.len() as u64 == before.length && stamp(&file)? == before).then_some((bytes, before))
}

pub(super) fn read_ts6(root: &Path, checksum: super::Checksum) -> Option<(Vec<u8>, FileStamp)> {
    use md5::{Digest, Md5};
    let chain = open_root(root)?;
    let mut budget = 32 * 1024 * 1024u64;
    let mut remaining = 4096usize;
    for server in std::fs::read_dir(root).ok()?.take(128).flatten() {
        let Some(dir) = open_child(chain.last()?, &server.file_name(), true) else {
            continue;
        };
        let Some(clients) = open_child(&dir, OsStr::new("clients"), true) else {
            continue;
        };
        let Ok(files) = std::fs::read_dir(server.path().join("clients")) else {
            continue;
        };
        for entry in files.flatten() {
            remaining = remaining.checked_sub(1)?;
            let name = entry.file_name();
            if !name
                .to_str()
                .and_then(|s| s.strip_prefix("avatar_"))
                .is_some_and(|s| {
                    matches!(s.len(), 40 | 64) && s.bytes().all(|b| (b'a'..=b'p').contains(&b))
                })
            {
                continue;
            }
            let Some(file) = open_child(&clients, &name, false) else {
                continue;
            };
            let Some(info) = stamp(&file) else { continue };
            budget = budget.checked_sub(info.length)?;
            if let Some((bytes, stamp)) = read_file(file) {
                // MD5 is the host's content identifier only. All image limits still apply.
                if Md5::digest(&bytes)[..] == checksum.0 {
                    return Some((bytes, stamp));
                }
            }
        }
    }
    None
}
