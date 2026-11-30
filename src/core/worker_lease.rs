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
        let directory = path.parent().ok_or("worker lock path has no parent")?;
        std::fs::create_dir_all(directory)
            .map_err(|error| format!("cannot create worker runtime directory: {error}"))?;
        let directory_metadata = std::fs::symlink_metadata(directory)
            .map_err(|error| format!("cannot inspect worker runtime directory: {error}"))?;
        if !directory_metadata.file_type().is_dir()
            || directory_metadata.uid() != unsafe { libc::geteuid() }
        {
            return Err(
                "worker runtime directory has an unsafe type or ownership".to_owned(),
            );
        }
        std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("cannot secure worker runtime directory: {error}"))?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .map_err(|error| format!("cannot open worker lock file: {error}"))?;
        let metadata = file.metadata().map_err(|error| error.to_string())?;
        if !metadata.file_type().is_file()
            || metadata.nlink() != 1
            || metadata.uid() != unsafe { libc::geteuid() }
        {
            return Err("worker lock file has unsafe type, ownership, or link count".to_owned());
        }
        file.set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|error| format!("cannot secure worker lock file: {error}"))?;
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
