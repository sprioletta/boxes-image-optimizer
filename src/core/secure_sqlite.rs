//! Secure directory-anchored SQLite database opening for worker-owned stores.
//!
//! Every parent component is traversed with openat(O_NOFOLLOW). The final
//! directory is pinned by an open file descriptor for the connection lifetime;
//! SQLite's database, WAL and SHM paths are resolved beneath that descriptor.

use rusqlite::{Connection, OpenFlags};
use std::ffi::CString;
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path};

const DIRECTORY_MODE: libc::mode_t = 0o700;
const DATABASE_MODE: libc::mode_t = 0o600;

pub fn open_database(path: &Path) -> Result<(Connection, File), String> {
    if !path.is_absolute() {
        return Err("database path must be absolute".to_owned());
    }
    let file_name = path
        .file_name()
        .ok_or_else(|| "database path has no file name".to_owned())?;
    if file_name.as_bytes().is_empty() || file_name.as_bytes().contains(&0) {
        return Err("database file name is invalid".to_owned());
    }

    let parent = path
        .parent()
        .ok_or_else(|| "database path has no parent directory".to_owned())?;
    let directory = open_or_create_directory(parent)?;
    let directory_fd = directory.as_raw_fd();
    let name = CString::new(file_name.as_bytes())
        .map_err(|_| "database file name contains a NUL byte".to_owned())?;

    // Open and validate the database entry relative to the pinned directory.
    let database_fd = unsafe {
        libc::openat(
            directory_fd,
            name.as_ptr(),
            libc::O_RDWR | libc::O_CREAT | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
            DATABASE_MODE,
        )
    };
    if database_fd < 0 {
        return Err(format!(
            "cannot securely open database file: {}",
            io::Error::last_os_error()
        ));
    }
    let database_file = unsafe { File::from_raw_fd(database_fd) };
    let mut before: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(database_fd, &mut before) } != 0 {
        return Err(format!(
            "cannot inspect database file: {}",
            io::Error::last_os_error()
        ));
    }
    validate_database_stat(&before)?;
    if unsafe { libc::fchmod(database_fd, DATABASE_MODE) } != 0 {
        return Err(format!(
            "cannot secure database permissions: {}",
            io::Error::last_os_error()
        ));
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        validate_sidecar(directory_fd, file_name.as_bytes(), suffix)?;
    }

    // SQLite appends -wal and -shm to this pathname. Since the directory fd
    // remains owned by the store, all three entries stay anchored to that
    // exact directory even if an ancestor is renamed after this point.
    let mut sqlite_path = format!("/proc/self/fd/{directory_fd}/").into_bytes();
    sqlite_path.extend_from_slice(file_name.as_bytes());
    let sqlite_path =
        CString::new(sqlite_path).map_err(|_| "database path contains a NUL byte".to_owned())?;
    let sqlite_path = Path::new(std::ffi::OsStr::from_bytes(sqlite_path.as_bytes()));
    // SQLite's NOFOLLOW flag rejects the /proc/self/fd directory anchor
    // itself on Linux. The directory is pinned and private (0700), the
    // database entry is pre-opened with openat(O_NOFOLLOW), and its device /
    // inode are revalidated after SQLite opens the anchored path.
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE;
    let connection = Connection::open_with_flags(sqlite_path, flags)
        .map_err(|error| format!("cannot open directory-anchored SQLite database: {error}"))?;

    let mut after: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe {
        libc::fstatat(
            directory_fd,
            name.as_ptr(),
            &mut after,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(format!(
            "cannot revalidate database file: {}",
            io::Error::last_os_error()
        ));
    }
    validate_database_stat(&after)?;
    if before.st_dev != after.st_dev || before.st_ino != after.st_ino {
        return Err("database file changed while it was being opened".to_owned());
    }

    drop(database_file);
    Ok((connection, directory))
}

fn open_or_create_directory(path: &Path) -> Result<File, String> {
    let mut current = unsafe {
        let fd = libc::open(
            c"/".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        );
        if fd < 0 {
            return Err(format!(
                "cannot open filesystem root: {}",
                io::Error::last_os_error()
            ));
        }
        File::from_raw_fd(fd)
    };

    for component in path.components() {
        let name = match component {
            Component::RootDir => continue,
            Component::Normal(name) => name,
            Component::CurDir => continue,
            Component::ParentDir | Component::Prefix(_) => {
                return Err("database directory path contains an unsafe component".to_owned());
            }
        };
        let name = CString::new(name.as_bytes())
            .map_err(|_| "database directory contains a NUL byte".to_owned())?;
        let mut next_fd = unsafe {
            libc::openat(
                current.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            )
        };
        if next_fd < 0 && io::Error::last_os_error().kind() == io::ErrorKind::NotFound {
            if unsafe { libc::mkdirat(current.as_raw_fd(), name.as_ptr(), DIRECTORY_MODE) } != 0 {
                let error = io::Error::last_os_error();
                // A concurrent creator is acceptable only if the subsequent
                // no-follow directory open succeeds.
                if error.kind() != io::ErrorKind::AlreadyExists {
                    return Err(format!("cannot create secure database directory: {error}"));
                }
            }
            next_fd = unsafe {
                libc::openat(
                    current.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
                )
            };
        }
        if next_fd < 0 {
            return Err(format!(
                "cannot securely traverse database directory: {}",
                io::Error::last_os_error()
            ));
        }
        current = unsafe { File::from_raw_fd(next_fd) };
    }

    let mut metadata: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(current.as_raw_fd(), &mut metadata) } != 0 {
        return Err(format!(
            "cannot inspect database directory: {}",
            io::Error::last_os_error()
        ));
    }
    let uid = unsafe { libc::geteuid() };
    if metadata.st_uid != uid {
        return Err("database directory is not owned by the current user".to_owned());
    }
    if unsafe { libc::fchmod(current.as_raw_fd(), DIRECTORY_MODE) } != 0 {
        return Err(format!(
            "cannot secure database directory permissions: {}",
            io::Error::last_os_error()
        ));
    }
    Ok(current)
}

fn validate_sidecar(
    directory_fd: libc::c_int,
    database_name: &[u8],
    suffix: &str,
) -> Result<(), String> {
    let mut name = database_name.to_vec();
    name.extend_from_slice(suffix.as_bytes());
    let name =
        CString::new(name).map_err(|_| "SQLite sidecar name contains a NUL byte".to_owned())?;
    let fd = unsafe {
        libc::openat(
            directory_fd,
            name.as_ptr(),
            libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::NotFound {
            return Ok(());
        }
        return Err(format!("cannot securely inspect SQLite sidecar: {error}"));
    }
    let sidecar = unsafe { File::from_raw_fd(fd) };
    let mut metadata: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut metadata) } != 0 {
        return Err(format!(
            "cannot inspect SQLite sidecar: {}",
            io::Error::last_os_error()
        ));
    }
    validate_database_stat(&metadata)?;
    if unsafe { libc::fchmod(fd, DATABASE_MODE) } != 0 {
        return Err(format!(
            "cannot secure SQLite sidecar permissions: {}",
            io::Error::last_os_error()
        ));
    }
    drop(sidecar);
    Ok(())
}

fn validate_database_stat(metadata: &libc::stat) -> Result<(), String> {
    if (metadata.st_mode & libc::S_IFMT) != libc::S_IFREG {
        return Err("database path is not a regular file".to_owned());
    }
    if metadata.st_nlink != 1 {
        return Err("database file has multiple hard links".to_owned());
    }
    if metadata.st_uid != unsafe { libc::geteuid() } {
        return Err("database file is not owned by the current user".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn private_test_dir() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "boxes-secure-sqlite-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(DIRECTORY_MODE)).unwrap();
        path
    }

    #[test]
    fn database_and_wal_are_created_under_the_pinned_directory() {
        let directory = private_test_dir();
        let path = directory.join("audit.sqlite3");
        let (connection, pinned_directory) = open_database(&path).unwrap();
        connection
            .pragma_update(None, "journal_mode", "WAL")
            .unwrap();
        connection
            .execute_batch("CREATE TABLE sample(value TEXT); INSERT INTO sample VALUES('durable');")
            .unwrap();
        assert!(directory.join("audit.sqlite3-wal").exists());
        assert!(directory.join("audit.sqlite3-shm").exists());
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            DATABASE_MODE
        );
        assert_eq!(
            pinned_directory.metadata().unwrap().permissions().mode() & 0o777,
            DIRECTORY_MODE
        );
        drop(connection);
        drop(pinned_directory);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn wal_remains_anchored_when_the_database_directory_is_renamed() {
        let directory = private_test_dir();
        let renamed = directory.with_extension("renamed");
        let path = directory.join("audit.sqlite3");
        let (connection, pinned_directory) = open_database(&path).unwrap();
        connection
            .pragma_update(None, "journal_mode", "WAL")
            .unwrap();
        connection
            .execute_batch("CREATE TABLE sample(value TEXT);")
            .unwrap();

        std::fs::rename(&directory, &renamed).unwrap();
        connection
            .execute("INSERT INTO sample VALUES('after-rename')", [])
            .unwrap();
        assert!(renamed.join("audit.sqlite3-wal").exists());
        assert!(renamed.join("audit.sqlite3-shm").exists());

        drop(connection);
        drop(pinned_directory);
        std::fs::remove_dir_all(renamed).unwrap();
    }

    #[test]
    fn rejects_symlink_in_database_parent_path() {
        let directory = private_test_dir();
        let real = directory.join("real");
        std::fs::create_dir(&real).unwrap();
        let link = directory.join("link");
        symlink(&real, &link).unwrap();
        assert!(open_database(&link.join("database.sqlite3")).is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn rejects_symlinked_sqlite_sidecars() {
        let directory = private_test_dir();
        let target = directory.join("outside");
        let database = directory.join("audit.sqlite3");
        let wal = directory.join("audit.sqlite3-wal");
        std::fs::write(&target, b"do-not-touch").unwrap();
        symlink(&target, &wal).unwrap();

        assert!(open_database(&database).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"do-not-touch");
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn rejects_database_hardlinks_without_changing_target() {
        let directory = private_test_dir();
        let target = directory.join("target.sqlite3");
        let link = directory.join("linked.sqlite3");
        std::fs::write(&target, b"preserve").unwrap();
        std::fs::hard_link(&target, &link).unwrap();
        assert!(open_database(&link).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"preserve");
        std::fs::remove_dir_all(directory).unwrap();
    }
}
