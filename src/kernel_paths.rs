// Copyright 2026 The Sashiko Authors
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     https://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! Where an out-of-tree driver's files live in the mainline kernel.
//!
//! The prompt material Sashiko picks by path, the maintainer notes, is
//! written in mainline's paths (`drivers/infiniband/`). A driver repository
//! has a layout of its own (`rdma/drv/ionic/`), so matching the notes'
//! patterns against it picks notes by coincidence of directory names. The
//! `[git.kernel_paths]` table says, per driver directory or file, where the
//! same code lives in mainline; path-keyed selection then sees only those
//! translated paths, and a file with no entry matches no path pattern. See
//! `designs/DESIGN_KERNEL_PATH_MAP.md`.

use serde::Deserialize;
use std::collections::BTreeMap;

/// A path in mainline's layout, translated from a driver path by a
/// [`KernelPathMap`]. Its own type so a driver path is never matched as a
/// kernel path by mistake.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct KernelPath(String);

impl KernelPath {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One entry: a driver directory (`from` ends with `/`) or file, and where
/// it lives in mainline, or `None` to exclude it from a shorter entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KernelPathEntry {
    pub from: String,
    pub to: Option<String>,
}

impl KernelPathEntry {
    fn is_dir(&self) -> bool {
        self.from.ends_with('/')
    }

    fn covers(&self, path: &str) -> bool {
        if self.is_dir() {
            path.starts_with(&self.from)
        } else {
            path == self.from
        }
    }
}

/// The `[git.kernel_paths]` table of an out-of-tree instance, validated
/// when Settings load: a bad entry stops the daemon and the worker alike,
/// naming it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(try_from = "BTreeMap<String, String>")]
pub struct KernelPathMap {
    /// Longest `from` first, so the most specific entry wins.
    entries: Vec<KernelPathEntry>,
}

impl KernelPathMap {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Every entry, longest first.
    pub fn entries(&self) -> &[KernelPathEntry] {
        &self.entries
    }

    /// Where `path`, relative to the driver repository, lives in mainline:
    /// the longest entry that covers it decides. `None` when no entry covers
    /// it or the deciding entry excludes it.
    pub fn translate(&self, path: &str) -> Option<KernelPath> {
        let entry = self.entries.iter().find(|e| e.covers(path))?;
        let to = entry.to.as_deref()?;
        let rest = if entry.is_dir() {
            &path[entry.from.len()..]
        } else {
            ""
        };
        Some(KernelPath(format!("{to}{rest}")))
    }

    /// The translated paths of `files`, each once, in their order; files no
    /// entry maps are left out.
    pub fn translate_all(&self, files: &[String]) -> Vec<KernelPath> {
        let mut out: Vec<KernelPath> = Vec::new();
        for file in files {
            if let Some(path) = self.translate(file)
                && !out.contains(&path)
            {
                out.push(path);
            }
        }
        out
    }
}

/// What the paths of the tree under review are, for the prompt material
/// picked by path.
#[derive(Debug, Clone, Copy)]
pub enum TreeLayout<'a> {
    /// The kernel itself: its paths are kernel paths.
    Kernel,
    /// An out-of-tree driver: its paths become kernel paths only through
    /// its map, and with an empty map none do.
    Driver(&'a KernelPathMap),
}

impl<'a> TreeLayout<'a> {
    /// A tree is a driver when it has a map or a kind "kernel" reference.
    /// Either is enough, so losing one setting never makes a driver's own
    /// paths read as kernel paths.
    pub fn of(map: &'a KernelPathMap, has_kernel_reference: bool) -> Self {
        if has_kernel_reference || !map.is_empty() {
            Self::Driver(map)
        } else {
            Self::Kernel
        }
    }

    pub fn is_out_of_tree(self) -> bool {
        matches!(self, Self::Driver(_))
    }

    /// The paths that path-keyed prompt material is matched against: a
    /// kernel's own files, or a driver's files that its map translates, each
    /// once. A driver without a map has none.
    pub fn note_paths(self, files: &[String]) -> Vec<String> {
        self.note_path_origins(files)
            .into_iter()
            .map(|(path, _)| path)
            .collect()
    }

    /// [`TreeLayout::note_paths`], each with the file of the tree it came
    /// from, so a reason can name both.
    pub fn note_path_origins(self, files: &[String]) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        for file in files {
            let path = match self {
                Self::Kernel => Some(file.clone()),
                Self::Driver(map) => map.translate(file).map(|path| path.0),
            };
            if let Some(path) = path
                && !out.iter().any(|(seen, _)| *seen == path)
            {
                out.push((path, file.clone()));
            }
        }
        out
    }
}

/// Why a path cannot be a key or a value of the table, if it cannot.
fn path_fault(path: &str) -> Option<&'static str> {
    if path.starts_with('/') {
        Some("must be relative to the repository root")
    } else if path.split('/').any(|c| c == ".." || c == ".") {
        Some("must not contain '.' or '..' components")
    } else if path.contains(['*', '?', '[', '\\']) {
        Some("must not contain wildcards or backslashes")
    } else if path.contains("//") {
        Some("must not contain an empty component")
    } else if path.chars().any(char::is_control) {
        Some("must not contain control characters")
    } else {
        None
    }
}

impl TryFrom<BTreeMap<String, String>> for KernelPathMap {
    type Error = String;

    fn try_from(table: BTreeMap<String, String>) -> Result<Self, Self::Error> {
        let mut entries = Vec::with_capacity(table.len());
        for (from, to) in table {
            let at = format!("git.kernel_paths {from:?}");
            if from.is_empty() || from == "/" {
                return Err(format!("{at}: the driver path must not be empty"));
            }
            if let Some(fault) = path_fault(&from) {
                return Err(format!("{at}: the driver path {fault}"));
            }
            let to = if to.is_empty() {
                None
            } else {
                if let Some(fault) = path_fault(&to) {
                    return Err(format!("{at} = {to:?}: the kernel path {fault}"));
                }
                if from.ends_with('/') != to.ends_with('/') {
                    return Err(format!(
                        "{at} = {to:?}: a directory (ending in '/') maps to a directory and a \
                         file to a file"
                    ));
                }
                Some(to)
            };
            entries.push(KernelPathEntry { from, to });
        }
        entries.sort_by(|a, b| b.from.len().cmp(&a.from.len()).then(a.from.cmp(&b.from)));
        Ok(Self { entries })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> Result<KernelPathMap, String> {
        KernelPathMap::try_from(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<BTreeMap<_, _>>(),
        )
    }

    fn ionic() -> KernelPathMap {
        map(&[
            ("eth/ionic/", "drivers/net/ethernet/pensando/ionic/"),
            ("eth/ionic/tests/", ""),
            ("rdma/drv/ionic/uapi/rdma/", "include/uapi/rdma/"),
            ("rdma/drv/ionic/", "drivers/infiniband/hw/ionic/"),
            ("Kbuild.ionic", "drivers/net/ethernet/pensando/ionic/Kbuild"),
        ])
        .expect("a valid map")
    }

    fn translated(map: &KernelPathMap, path: &str) -> Option<String> {
        map.translate(path).map(|p| p.as_str().to_string())
    }

    /// The longest entry decides; an empty value excludes its subtree; a
    /// file entry maps that file only; an unmapped path has no kernel path.
    #[test]
    fn the_longest_entry_decides_where_a_path_lives() {
        let m = ionic();
        assert_eq!(
            translated(&m, "eth/ionic/ionic_lif.c").as_deref(),
            Some("drivers/net/ethernet/pensando/ionic/ionic_lif.c")
        );
        assert_eq!(translated(&m, "eth/ionic/tests/ntuple/run.sh"), None);
        assert_eq!(
            translated(&m, "rdma/drv/ionic/uapi/rdma/ionic-abi.h").as_deref(),
            Some("include/uapi/rdma/ionic-abi.h")
        );
        assert_eq!(
            translated(&m, "rdma/drv/ionic/ionic_ibdev.c").as_deref(),
            Some("drivers/infiniband/hw/ionic/ionic_ibdev.c")
        );
        assert_eq!(
            translated(&m, "Kbuild.ionic").as_deref(),
            Some("drivers/net/ethernet/pensando/ionic/Kbuild")
        );
        assert_eq!(translated(&m, "Kbuild.ionic.orig"), None);
        assert_eq!(translated(&m, "rdma/drv/peermem/peer_mem.c"), None);
        assert_eq!(translated(&m, "tools/package.sh"), None);
        assert_eq!(translated(&m, "eth/ionicx/a.c"), None);
        assert!(
            KernelPathMap::default()
                .translate("eth/ionic/a.c")
                .is_none()
        );
    }

    #[test]
    fn translate_all_keeps_mapped_paths_once_in_order() {
        let files = [
            "tools/x.sh",
            "eth/ionic/a.c",
            "rdma/drv/ionic/b.c",
            "eth/ionic/a.c",
        ]
        .map(String::from);
        let out: Vec<String> = ionic()
            .translate_all(&files)
            .into_iter()
            .map(|p| p.0)
            .collect();
        assert_eq!(
            out,
            [
                "drivers/net/ethernet/pensando/ionic/a.c",
                "drivers/infiniband/hw/ionic/b.c"
            ]
        );
    }

    /// A tree with a map or a kernel reference is a driver; a driver's
    /// notes see only the translated paths, and none without a map; a
    /// kernel's notes see its own paths.
    #[test]
    fn the_layout_decides_which_paths_notes_see() {
        let m = ionic();
        let empty = KernelPathMap::default();
        let files = ["eth/ionic/a.c", "tools/x.sh"].map(String::from);
        assert!(!TreeLayout::of(&empty, false).is_out_of_tree());
        assert!(TreeLayout::of(&empty, true).is_out_of_tree());
        assert!(TreeLayout::of(&m, false).is_out_of_tree());
        assert_eq!(TreeLayout::of(&empty, false).note_paths(&files), files);
        assert_eq!(
            TreeLayout::of(&m, true).note_paths(&files),
            ["drivers/net/ethernet/pensando/ionic/a.c"]
        );
        assert!(TreeLayout::of(&empty, true).note_paths(&files).is_empty());
    }

    /// Each kind of bad entry is refused, naming the entry.
    #[test]
    fn a_bad_entry_is_refused_by_name() {
        for (pairs, wanted) in [
            (vec![("", "drivers/")], "must not be empty"),
            (vec![("/eth/", "drivers/")], "relative"),
            (vec![("eth/", "/drivers/")], "relative"),
            (vec![("eth/../x/", "drivers/")], "'..'"),
            (vec![("eth/", "drivers/./x/")], "'..'"),
            (vec![("eth/*/", "drivers/")], "wildcards"),
            (vec![("eth//x/", "drivers/")], "empty component"),
            (vec![("eth/", "drivers/x.c")], "directory"),
            (vec![("eth/x.c", "drivers/")], "directory"),
        ] {
            let err = map(&pairs).expect_err("a bad entry");
            assert!(err.contains(wanted), "{pairs:?}: {err}");
            assert!(err.contains("git.kernel_paths"), "{err}");
        }
    }
}
