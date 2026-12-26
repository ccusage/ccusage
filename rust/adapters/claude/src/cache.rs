use std::{
    env, fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[cfg(unix)]
pub(crate) mod index;
#[cfg(unix)]
pub(crate) mod policy;

fn ensure_directory(parent: &Path) -> io::Result<fs::Metadata> {
    let meta = match fs::symlink_metadata(parent) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            if let Err(error) = builder.create(parent)
                && error.kind() != io::ErrorKind::AlreadyExists
            {
                return Err(error);
            }
            fs::symlink_metadata(parent)?
        }
        result => result?,
    };
    if !meta.is_dir() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(meta)
}

pub(crate) fn directory() -> io::Result<PathBuf> {
    let parent = env::temp_dir().join("ccusage-semaphore");
    #[cfg(not(unix))]
    ensure_directory(&parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let meta = ensure_directory(&parent)?;
        let owner = rustix::process::geteuid().as_raw();
        if meta.uid() != owner || meta.mode() & 0o022 != 0 {
            // NOTE(2026-12-25): Old entries and open writer handles survive a permission change. A fresh directory isolates the upgraded cache.
            let private = parent.with_file_name(format!("ccusage-semaphore-{owner}"));
            let checked = ensure_directory(&private)?;
            if checked.uid() != owner || checked.mode() & 0o077 != 0 {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            return Ok(private);
        }
        if meta.mode() & 0o077 != 0 {
            let directory = fs::File::open(&parent)?;
            let opened = directory.metadata()?;
            if !opened.is_dir()
                || opened.uid() != owner
                || (opened.dev(), opened.ino()) != (meta.dev(), meta.ino())
            {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            directory.set_permissions(fs::Permissions::from_mode(opened.mode() & 0o700))?;
        }
    }
    Ok(parent)
}

pub(crate) fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}

pub(crate) fn roots() -> Option<Vec<Vec<u8>>> {
    ccusage_core::cli::home::claude_config_dirs()
        .into_dirs()
        .into_iter()
        .map(|dir| std::path::absolute(dir).map(|path| path.into_os_string().into_encoded_bytes()))
        .collect::<std::io::Result<Vec<_>>>()
        .ok()
}
