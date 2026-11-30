//! Process-wide singleton lease for the per-user worker.
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// Holds an OS advisory lock for the complete worker lifetime.
pub struct WorkerLease {
    _file: File,
    instance_id: String,
    pid: u32,
}

impl WorkerLease {
    pub fn acquire() -> Result<Self, String> {
        Self::acquire_at(&runtime_directory()?.join("worker.lock"))
    }

    fn acquire_at(path: &std::path::Path) -> Result<Self, String> {
        use std::ffi::CString;
        use std::os::fd::{FromRawFd, OwnedFd};
        use std::os::unix::ffi::OsStrExt;

        let file_name = path
            .file_name()
            .filter(|name| !name.is_empty())
            .ok_or("worker lock path has no file name")?;
        let directory_path = path.parent().ok_or("worker lock path has no parent")?;
        if !directory_path.is_absolute() {
            return Err("worker lock directory must be an absolute path".to_owned());
        }

        // Walk from / using directory descriptors. Every component is opened
        // with O_NOFOLLOW, so a symlink in any ancestor cannot redirect us.
        let root_name = CString::new("/").expect("static path has no NUL");
        let root_fd = unsafe {
            libc::open(
                root_name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        };
        if root_fd < 0 {
            return Err(format!(
                "cannot open filesystem root: {}",
                std::io::Error::last_os_error()
            ));
        }
        let mut directory = unsafe { OwnedFd::from_raw_fd(root_fd) };
        let mut traversed_component = false;

        for component in directory_path.components() {
            use std::path::Component;
            let name = match component {
                Component::RootDir => continue,
                Component::Normal(name) => name,
                Component::CurDir | Component::ParentDir | Component::Prefix(_) => {
                    return Err("worker lock directory contains an unsafe path component".to_owned());
                }
            };
            traversed_component = true;
            let name = CString::new(name.as_bytes())
                .map_err(|_| "worker lock directory contains a NUL byte")?;
            let flags = libc::O_RDONLY
                | libc::O_DIRECTORY
                | libc::O_CLOEXEC
                | libc::O_NOFOLLOW;
            let mut next_fd = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), flags) };
            if next_fd < 0
                && std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOENT)
            {
                let mkdir_result =
                    unsafe { libc::mkdirat(directory.as_raw_fd(), name.as_ptr(), 0o700) };
                if mkdir_result != 0
                    && std::io::Error::last_os_error().raw_os_error() != Some(libc::EEXIST)
                {
                    return Err(format!(
                        "cannot create worker runtime directory component: {}",
                        std::io::Error::last_os_error()
                    ));
                }
                next_fd = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), flags) };
            }
            if next_fd < 0 {
                return Err(format!(
                    "cannot securely open worker runtime directory component: {}",
                    std::io::Error::last_os_error()
                ));
            }
            directory = unsafe { OwnedFd::from_raw_fd(next_fd) };
        }

        if !traversed_component {
            return Err("worker lock directory cannot be the filesystem root".to_owned());
        }
        let directory = File::from(directory);
        let directory_metadata = directory
            .metadata()
            .map_err(|error| format!("cannot inspect worker runtime directory: {error}"))?;
        if !directory_metadata.file_type().is_dir()
            || directory_metadata.uid() != unsafe { libc::geteuid() }
        {
            return Err("worker runtime directory has an unsafe type or ownership".to_owned());
        }
        if unsafe { libc::fchmod(directory.as_raw_fd(), 0o700) } != 0 {
            return Err(format!(
                "cannot secure worker runtime directory: {}",
                std::io::Error::last_os_error()
            ));
        }

        let file_name = CString::new(file_name.as_bytes())
            .map_err(|_| "worker lock file name contains a NUL byte")?;
        let lock_fd = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                file_name.as_ptr(),
                libc::O_RDWR
                    | libc::O_CREAT
                    | libc::O_CLOEXEC
                    | libc::O_NOFOLLOW
                    | libc::O_NONBLOCK,
                0o600,
            )
        };
        if lock_fd < 0 {
            return Err(format!(
                "cannot securely open worker lock file: {}",
                std::io::Error::last_os_error()
            ));
        }
        let file = unsafe { File::from_raw_fd(lock_fd) };
        let metadata = file.metadata().map_err(|error| error.to_string())?;
        if !metadata.file_type().is_file()
            || metadata.nlink() != 1
            || metadata.uid() != unsafe { libc::geteuid() }
        {
            return Err("worker lock file has unsafe type, ownership, or link count".to_owned());
        }
        if unsafe { libc::fchmod(file.as_raw_fd(), 0o600) } != 0 {
            return Err(format!(
                "cannot secure worker lock file: {}",
                std::io::Error::last_os_error()
            ));
        }
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(format!(
                "another worker instance already holds the singleton lease: {}",
                std::io::Error::last_os_error()
            ));
        }

        let pid = std::process::id();
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| error.to_string())?
            .as_nanos();
        let instance_id = format!("{pid}-{timestamp}");
        Ok(Self {
            _file: file,
            instance_id,
            pid,
        })
    }

    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }
}

fn runtime_directory() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("XDG_RUNTIME_DIR") {
        return Ok(PathBuf::from(path).join("boxes-image-optimizer"));
    }
    if let Some(path) = std::env::var_os("XDG_STATE_HOME") {
        return Ok(PathBuf::from(path).join("boxes-image-optimizer/runtime"));
    }
    let home = std::env::var_os("HOME").ok_or("HOME unavailable")?;
    Ok(PathBuf::from(home).join(".local/state/boxes-image-optimizer/runtime"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_symlink_runtime_directory_without_changing_target_permissions() {
        let root = std::env::temp_dir().join(format!(
            "boxes-worker-symlink-dir-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let target = root.join("target");
        let link = root.join("runtime");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        assert!(WorkerLease::acquire_at(&link.join("worker.lock")).is_err());
        assert_eq!(
            std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert!(!target.join("worker.lock").exists());

        std::fs::remove_file(&link).unwrap();
        std::fs::remove_dir(&target).unwrap();
        std::fs::remove_dir(&root).unwrap();
    }

    #[test]
    fn rejects_symlink_in_ancestor_directory() {
        let root = std::env::temp_dir().join(format!(
            "boxes-worker-ancestor-symlink-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let target = root.join("target");
        let parent = root.join("parent");
        std::fs::create_dir_all(&target).unwrap();
        std::os::unix::fs::symlink(&target, &parent).unwrap();

        assert!(WorkerLease::acquire_at(&parent.join("nested/worker.lock")).is_err());
        assert!(!target.join("nested").exists());

        std::fs::remove_file(&parent).unwrap();
        std::fs::remove_dir(&target).unwrap();
        std::fs::remove_dir(&root).unwrap();
    }

    #[test]
    fn rejected_hard_link_does_not_change_target_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let root = std::env::temp_dir().join(format!(
            "boxes-worker-hardlink-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let target = root.join("target-file");
        let lock = root.join("worker.lock");
        std::fs::write(&target, b"unrelated user data").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::hard_link(&target, &lock).unwrap();

        assert!(WorkerLease::acquire_at(&lock).is_err());
        assert_eq!(
            std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o644
        );

        std::fs::remove_file(lock).unwrap();
        std::fs::remove_file(target).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn singleton_lease_rejects_second_instance_and_releases_on_drop() {
        let path = std::env::temp_dir().join(format!(
            "boxes-worker-lease-{}-{}/worker.lock",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let first = WorkerLease::acquire_at(&path).unwrap();
        assert_eq!(first.pid(), std::process::id());
        assert!(WorkerLease::acquire_at(&path).is_err());
        drop(first);
        let second = WorkerLease::acquire_at(&path).unwrap();
        assert_eq!(second.pid(), std::process::id());
        drop(second);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(path.parent().unwrap());
    }
}
