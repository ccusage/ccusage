use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use ccusage_adapter_common::{Split, map_parallel, source::SourceOptions};
use ccusage_cli::home::path_identity;
use ccusage_core::fast::FxHashMap;

use crate::{Result, adapter::pi, cli::NamedPiStore};

#[derive(Eq, Hash, PartialEq)]
enum Transcript {
    #[cfg(any(unix, windows))]
    File(u64, u64),
    Path(PathBuf),
}

fn transcript(file: &Path) -> Transcript {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(stat) = file.metadata()
            && stat.ino() != 0
        {
            return Transcript::File(stat.dev(), stat.ino());
        }
    }
    #[cfg(windows)]
    if let Ok(stat) = std::fs::File::open(file).and_then(winapi_util::file::information)
        && stat.file_index() != 0
    {
        return Transcript::File(stat.volume_serial_number(), stat.file_index());
    }
    Transcript::Path(path_identity(file))
}

fn check_overlap(label: &str, conflicts: BTreeSet<&str>) -> Result<()> {
    if !conflicts.is_empty() {
        let others = conflicts.into_iter().collect::<Vec<_>>().join(", ");
        return Err(crate::cli_error(format!(
            "Invalid ccusage config: {label} paths overlap {others}"
        )));
    }
    Ok(())
}

pub(super) fn resolve_pi_stores(
    stores: &[NamedPiStore],
    default_pi: SourceOptions<'_>,
    single_thread: bool,
) -> Result<Vec<pi::Store>> {
    if stores.is_empty() {
        return Ok(Vec::new());
    }
    struct StoreSpec<'a> {
        name: Option<&'a str>,
        label: String,
        paths: Vec<PathBuf>,
    }

    let mut specs = vec![StoreSpec {
        name: None,
        label: "default pi store".into(),
        paths: pi::default_paths(default_pi.pi_path, default_pi.pi_agent_dir)?,
    }];
    for store in stores {
        specs.push(StoreSpec {
            name: Some(&store.name),
            label: format!("pi.stores name '{}'", store.name),
            paths: pi::named_store_paths(&store.path)?,
        });
    }

    let mut owners = BTreeMap::<PathBuf, &str>::new();
    for spec in &specs {
        let mut conflicts = BTreeSet::new();
        for path in &spec.paths {
            let key = path_identity(path);
            if spec.name.is_some()
                && let Some((_, &label)) =
                    owners.iter().find(|(owned, _)| paths_overlap(&key, owned))
            {
                conflicts.insert(label);
            } else {
                owners.insert(key, &spec.label);
            }
        }
        check_overlap(&spec.label, conflicts)?;
    }

    let discovered = map_parallel(&specs, single_thread, Split::ByCount, |spec| {
        let source = match spec.name {
            None => pi::Store::primary(spec.paths.clone()),
            Some(name) => pi::Store::named(
                Box::leak(name.to_owned().into_boxed_str()),
                spec.paths.clone(),
            ),
        };
        let ids = source
            .transcripts()
            .iter()
            .map(|path| transcript(path))
            .collect::<Vec<_>>();
        (source, ids)
    });

    let mut seen = FxHashMap::default();
    let mut resolved = Vec::with_capacity(discovered.len());
    for (spec, (source, ids)) in specs.iter().zip(discovered) {
        let mut conflicts = BTreeSet::new();
        for id in ids {
            let owner = *seen.entry(id).or_insert(spec.label.as_str());
            if owner != spec.label {
                conflicts.insert(owner);
            }
        }
        check_overlap(&spec.label, conflicts)?;
        resolved.push(source);
    }
    Ok(resolved)
}

fn paths_overlap(left: &Path, right: &Path) -> bool {
    left == right || left.starts_with(right) || right.starts_with(left)
}
