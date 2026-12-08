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

/// One finding of [`audit`], logged when the daemon starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuditFinding {
    /// A driver (it has a kernel reference) with no map: no maintainer note
    /// is picked by path for it.
    NoMap,
    /// A map without a kernel reference: the tree is still a driver.
    MapWithoutKernelReference,
    /// A map value mainline does not have at `revision`: a typo, or a path
    /// mainline has moved since the map was written.
    TargetMissing {
        from: String,
        to: String,
        revision: String,
    },
    /// The mainline revision the targets are checked against is not in the
    /// kernel reference's repository (a shallow clone of an older kernel),
    /// or there is no kernel reference: targets are not checked.
    TargetsUnchecked { revision: Option<String> },
    /// C sources of the driver under `dir` that no entry covers, neither
    /// mapped nor excluded with an empty value: likely a directory the map
    /// was not told about.
    UncoveredSources { dir: String, files: usize },
    /// The map entries whose files a maintainer note's path patterns can
    /// pick, for the log: what the map does.
    NoteReach { note: String, entries: Vec<String> },
    /// No code-notes set is an ancestor of the kernel reference's pin, so
    /// every set describes a newer kernel and the driver gets no code notes.
    NotesNewerThanReference { pin: String },
}

impl std::fmt::Display for AuditFinding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoMap => write!(
                f,
                "this is an out-of-tree tree with no [git.kernel_paths]; no maintainer note is \
                 picked for it by path"
            ),
            Self::MapWithoutKernelReference => write!(
                f,
                "[git.kernel_paths] is set but no kind = \"kernel\" reference is attached; the \
                 tree is still treated as out-of-tree"
            ),
            Self::TargetMissing { from, to, revision } => write!(
                f,
                "git.kernel_paths {from:?} = {to:?}: mainline has no {to} at {revision}"
            ),
            Self::TargetsUnchecked {
                revision: Some(rev),
            } => write!(
                f,
                "git.kernel_paths targets not checked: the kernel reference's repository does \
                 not have mainline revision {rev}"
            ),
            Self::TargetsUnchecked { revision: None } => write!(
                f,
                "git.kernel_paths targets not checked: no kernel reference or code-notes set to \
                 check them against"
            ),
            Self::UncoveredSources { dir, files } => write!(
                f,
                "{files} C source file(s) under {dir} match no git.kernel_paths entry; map the \
                 directory, or exclude it with an empty value"
            ),
            Self::NotesNewerThanReference { pin } => write!(
                f,
                "no code-notes set is an ancestor of the kernel reference at {pin}; every set \
                 describes a newer kernel, so this tree's reviews get no code notes"
            ),
            Self::NoteReach { note, entries } => write!(
                f,
                "maintainer note {note:?} can be picked by path for {}",
                entries.join(", ")
            ),
        }
    }
}

impl AuditFinding {
    /// Whether the finding is worth a warning rather than a line of
    /// information.
    pub fn is_warning(&self) -> bool {
        !matches!(
            self,
            Self::NoteReach { .. } | Self::TargetsUnchecked { revision: None }
        )
    }
}

/// A mainline revision, and whether mainline has a path there (`None` when
/// it cannot be told).
pub type MainlineLookup<'a> = (&'a str, &'a dyn Fn(&str) -> Option<bool>);

/// What [`audit`] reads, gathered by the caller so the audit itself needs
/// no git.
pub struct AuditInputs<'a> {
    pub map: &'a KernelPathMap,
    pub has_kernel_reference: bool,
    /// Every file of the driver tree at its HEAD.
    pub tree_files: &'a [String],
    pub notes: &'a [crate::notes::maintainer_notes::MaintainerNote],
    /// The mainline revision the targets are checked against, and whether
    /// mainline has each target there; `None` when it cannot be told.
    pub mainline: Option<MainlineLookup<'a>>,
}

/// What an out-of-tree tree's map does and where it falls short. An in-tree
/// kernel (no map, no kernel reference) has nothing to report.
pub fn audit(inputs: &AuditInputs<'_>) -> Vec<AuditFinding> {
    let map = inputs.map;
    let layout = TreeLayout::of(map, inputs.has_kernel_reference);
    if !layout.is_out_of_tree() {
        return Vec::new();
    }
    if map.is_empty() {
        return vec![AuditFinding::NoMap];
    }
    let mut out = Vec::new();
    if !inputs.has_kernel_reference {
        out.push(AuditFinding::MapWithoutKernelReference);
    }
    match inputs.mainline {
        Some((revision, has)) => {
            let mut unknown = false;
            for entry in map.entries() {
                let Some(to) = entry.to.as_deref() else {
                    continue;
                };
                match has(to.trim_end_matches('/')) {
                    Some(true) => {}
                    Some(false) => out.push(AuditFinding::TargetMissing {
                        from: entry.from.clone(),
                        to: to.to_string(),
                        revision: revision.to_string(),
                    }),
                    None => unknown = true,
                }
            }
            if unknown {
                out.push(AuditFinding::TargetsUnchecked {
                    revision: Some(revision.to_string()),
                });
            }
        }
        None => out.push(AuditFinding::TargetsUnchecked { revision: None }),
    }
    let mut uncovered: BTreeMap<String, usize> = BTreeMap::new();
    for file in inputs.tree_files {
        let is_source = file.ends_with(".c") || file.ends_with(".h");
        if is_source && !map.entries().iter().any(|e| e.covers(file)) {
            let parts: Vec<&str> = file.split('/').collect();
            let dir = match parts.len() {
                1 => "(the root)".to_string(),
                2 => format!("{}/", parts[0]),
                _ => format!("{}/{}/", parts[0], parts[1]),
            };
            *uncovered.entry(dir).or_default() += 1;
        }
    }
    out.extend(
        uncovered
            .into_iter()
            .map(|(dir, files)| AuditFinding::UncoveredSources { dir, files }),
    );
    for note in inputs.notes {
        if note.paths.iter().any(|p| p.trim() == "*") {
            continue;
        }
        let mut entries: Vec<String> = Vec::new();
        for file in inputs.tree_files {
            let Some(entry) = map.entries().iter().find(|e| e.covers(file)) else {
                continue;
            };
            let Some(path) = map.translate(file) else {
                continue;
            };
            let label = format!("{} ({})", entry.from, entry.to.as_deref().unwrap_or(""));
            if !entries.contains(&label)
                && note.match_reason(&[path.0], &Default::default()).is_some()
            {
                entries.push(label);
            }
        }
        if !entries.is_empty() {
            out.push(AuditFinding::NoteReach {
                note: note.title.clone(),
                entries,
            });
        }
    }
    out
}

/// Runs `git` in `repo` and returns its stdout, or `None` when it fails.
fn git_output(repo: &std::path::Path, args: &[&str]) -> Option<String> {
    let out = crate::git_cmd::in_dir(repo).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// [`audit`] of the tree `settings` names, gathering what it reads with git:
/// the tree's files at HEAD, the maintainer notes and code-notes sets in
/// `prompts_dir`, and, in the kernel reference's repository, whether
/// mainline has each target at the newest set's revision. Blocking: git
/// runs synchronously, once per target.
pub fn audit_tree(
    settings: &crate::settings::Settings,
    prompts_dir: &std::path::Path,
) -> Vec<AuditFinding> {
    let map = &settings.git.kernel_paths;
    let kernel = settings
        .git
        .references
        .iter()
        .find(|r| r.kind == crate::settings::ReferenceKind::Kernel);
    if map.is_empty() && kernel.is_none() {
        return Vec::new();
    }
    let repo = std::path::Path::new(&settings.git.repository_path);
    let tree_files: Vec<String> = git_output(repo, &["ls-tree", "-r", "--name-only", "HEAD"])
        .map(|out| out.lines().map(str::to_string).collect())
        .unwrap_or_default();
    let notes = crate::notes::maintainer_notes::load_maintainer_notes(prompts_dir);
    // The newest set by commit time in the kernel repository: set names are
    // version strings, which do not sort as text ("10.1" < "7.3").
    let kernel_repo = kernel.map(|k| std::path::PathBuf::from(&k.path));
    let revision = kernel_repo.as_ref().and_then(|kr| {
        crate::notes::select::load_sets(prompts_dir)
            .into_iter()
            .filter_map(|set| {
                let time = git_output(kr, &["show", "-s", "--format=%ct", &set.manifest.revision])?
                    .trim()
                    .parse::<i64>()
                    .ok()?;
                Some((time, set.manifest.revision))
            })
            .max()
            .map(|(_, rev)| rev)
    });
    let has = |path: &str| -> Option<bool> {
        let (kr, rev) = (kernel_repo.as_ref()?, revision.as_ref()?);
        let out = crate::git_cmd::in_dir(kr)
            .args(["cat-file", "-e", &format!("{rev}:{path}")])
            .output()
            .ok()?;
        Some(out.status.success())
    };
    let mainline = revision
        .as_deref()
        .map(|rev| (rev, &has as &dyn Fn(&str) -> Option<bool>));
    let mut findings = audit(&AuditInputs {
        map,
        has_kernel_reference: kernel.is_some(),
        tree_files: &tree_files,
        notes: &notes,
        mainline,
    });
    if let (Some(kernel), Some(kr)) = (kernel, kernel_repo.as_ref())
        && let Some(finding) = notes_newer_than_reference(kr, kernel, prompts_dir)
    {
        findings.push(finding);
    }
    findings
}

/// [`AuditFinding::NotesNewerThanReference`] when the kernel reference's
/// pin resolves, some set's revision is known to its repository, and none
/// is an ancestor of the pin: the case in which a driver's reviews get no
/// code notes.
pub(crate) fn notes_newer_than_reference(
    kernel_repo: &std::path::Path,
    kernel: &crate::settings::ReferenceSettings,
    prompts_dir: &std::path::Path,
) -> Option<AuditFinding> {
    let pin_name = kernel.revision.as_deref().unwrap_or("HEAD");
    let pin = git_output(
        kernel_repo,
        &["rev-parse", "--verify", &format!("{pin_name}^{{commit}}")],
    )?;
    let pin = pin.trim();
    let known: Vec<String> = crate::notes::select::load_sets(prompts_dir)
        .into_iter()
        .map(|set| set.manifest.revision)
        .filter(|rev| {
            git_output(
                kernel_repo,
                &["cat-file", "-e", &format!("{rev}^{{commit}}")],
            )
            .is_some()
        })
        .collect();
    let any_ancestor = known.iter().any(|rev| {
        crate::git_cmd::in_dir(kernel_repo)
            .args(["merge-base", "--is-ancestor", rev, pin])
            .status()
            .is_ok_and(|status| status.success())
    });
    (!known.is_empty() && !any_ancestor).then(|| AuditFinding::NotesNewerThanReference {
        pin: pin_name.to_string(),
    })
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

    fn note(title: &str, paths: &str) -> crate::notes::maintainer_notes::MaintainerNote {
        crate::notes::maintainer_notes::MaintainerNote::parse(
            "n",
            &format!("+++\ntitle = \"{title}\"\npaths = [{paths}]\n+++\nbody\n"),
        )
        .unwrap()
    }

    /// The audit reports nothing for a kernel, only the missing map for a
    /// driver without one, and otherwise: a map without a kernel reference,
    /// a target mainline lacks, sources no entry covers (an excluded
    /// directory is covered), and which entries each path-picked note can
    /// reach (a note for every patch is left out).
    #[test]
    fn the_audit_says_what_the_map_does_and_where_it_falls_short() {
        let m = ionic();
        let empty = KernelPathMap::default();
        let files: Vec<String> = [
            "eth/ionic/ionic_lif.c",
            "eth/ionic/tests/t.c",
            "rdma/drv/ionic/ionic_ibdev.c",
            "mdev/mdev_drv.c",
            "mdev/kcompat.h",
            "tools/decode.c",
            "README",
        ]
        .map(String::from)
        .into();
        let notes = [
            note("General", "\"*\""),
            note("RDMA User ABI", "\"drivers/infiniband/\", \"rdma/\""),
            note("Build System", "\"tools/\""),
        ];
        let has = |path: &str| Some(path != "drivers/infiniband/hw/ionic");
        let unknown = |_: &str| None;
        let inputs = |map, kernel_ref, mainline| AuditInputs {
            map,
            has_kernel_reference: kernel_ref,
            tree_files: &files,
            notes: &notes,
            mainline,
        };
        assert!(audit(&inputs(&empty, false, None)).is_empty());
        assert_eq!(
            audit(&inputs(&empty, true, Some(("rev", &has)))),
            [AuditFinding::NoMap]
        );

        let found = audit(&inputs(&m, false, Some(("rev", &has))));
        assert!(found.contains(&AuditFinding::MapWithoutKernelReference));
        assert!(found.contains(&AuditFinding::TargetMissing {
            from: "rdma/drv/ionic/".into(),
            to: "drivers/infiniband/hw/ionic/".into(),
            revision: "rev".into(),
        }));
        assert!(found.contains(&AuditFinding::UncoveredSources {
            dir: "mdev/".into(),
            files: 2
        }));
        assert!(found.contains(&AuditFinding::UncoveredSources {
            dir: "tools/".into(),
            files: 1
        }));
        assert!(
            !found
                .iter()
                .any(|f| matches!(f, AuditFinding::UncoveredSources { dir, .. } if dir.starts_with("eth/"))),
            "{found:?}"
        );
        assert!(found.contains(&AuditFinding::NoteReach {
            note: "RDMA User ABI".into(),
            entries: vec!["rdma/drv/ionic/ (drivers/infiniband/hw/ionic/)".into()],
        }));
        assert!(
            !found.iter().any(
                |f| matches!(f, AuditFinding::NoteReach { note, .. } if note != "RDMA User ABI")
            ),
            "General is for every patch and Build System's tools/ is unmapped: {found:?}"
        );

        let unchecked = audit(&inputs(&m, true, Some(("rev", &unknown))));
        assert!(unchecked.contains(&AuditFinding::TargetsUnchecked {
            revision: Some("rev".into())
        }));
        assert!(
            audit(&inputs(&m, true, None))
                .contains(&AuditFinding::TargetsUnchecked { revision: None })
        );
        assert!(
            !AuditFinding::NoteReach {
                note: String::new(),
                entries: vec![]
            }
            .is_warning()
        );
        assert!(AuditFinding::NoMap.is_warning());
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

#[cfg(test)]
mod deployed_layouts {
    use super::*;

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/kernel_path_map")
                .join(name),
        )
        .unwrap()
    }

    fn layout(instance: &str) -> (KernelPathMap, Vec<String>) {
        let table: BTreeMap<String, String> =
            toml::from_str(&fixture(&format!("{instance}.toml"))).unwrap();
        let files = fixture(&format!("{instance}.files"))
            .lines()
            .map(str::to_string)
            .collect();
        (KernelPathMap::try_from(table).unwrap(), files)
    }

    fn notes() -> Vec<crate::notes::maintainer_notes::MaintainerNote> {
        crate::notes::maintainer_notes::load_maintainer_notes(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("projects/linux/prompts"),
        )
    }

    /// The maintainer notes a deployed driver can get by path, per map
    /// entry, and nothing for the audit to warn about: every C source
    /// directory is mapped or excluded. Each file list is a few made-up
    /// names per directory of the deployed tree, not the tree itself. A
    /// change to an upstream note, or to the matcher, that changes what
    /// these drivers get fails here, so it reaches their reviews only after
    /// someone has looked at it.
    #[test]
    fn the_deployed_driver_layouts_get_these_notes_by_path() {
        let notes = notes();
        let reach = |instance: &str| {
            let (map, files) = layout(instance);
            let found = audit(&AuditInputs {
                map: &map,
                has_kernel_reference: true,
                tree_files: &files,
                notes: &notes,
                mainline: None,
            });
            let warnings: Vec<_> = found.iter().filter(|f| f.is_warning()).collect();
            assert!(warnings.is_empty(), "{instance}: {warnings:?}");
            found
                .into_iter()
                .filter_map(|f| match f {
                    AuditFinding::NoteReach { note, entries } => Some((note, entries)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let pinned = |rows: &[(&str, &[&str])]| {
            rows.iter()
                .map(|(note, entries)| {
                    (
                        note.to_string(),
                        entries.iter().map(|e| e.to_string()).collect::<Vec<_>>(),
                    )
                })
                .collect::<Vec<_>>()
        };
        let eth = "eth/ionic/ (drivers/net/ethernet/pensando/ionic/)";
        let rdma = "rdma/drv/ionic/ (drivers/infiniband/hw/ionic/)";
        let uapi = "rdma/drv/ionic/uapi/rdma/ (include/uapi/rdma/)";
        let core = "core/ (drivers/net/ethernet/amd/pds_core/)";
        assert_eq!(
            reach("driver-a"),
            pinned(&[
                ("Networking, BPF, and RDMA Fixes Policy", &[eth, rdma, uapi]),
                ("Networking Drivers", &[eth]),
                ("RDMA User ABI", &[rdma, uapi]),
            ])
        );
        assert_eq!(
            reach("driver-b"),
            pinned(&[
                ("Networking, BPF, and RDMA Fixes Policy", &[core]),
                ("Networking Drivers", &[core]),
            ])
        );
    }

    /// Files of the deployed layouts that no longer get a note by the
    /// coincidence of a directory name: CI and packaging scripts, test
    /// harnesses, and out-of-tree-only modules.
    #[test]
    fn unmapped_driver_files_get_no_note_by_path() {
        let notes = notes();
        for (instance, file) in [
            ("driver-a", "tools/package.sh"),
            ("driver-a", "rdma/test-res/test_res.cc"),
            ("driver-a", "rdma/drv/peermem/peer_mem.c"),
            ("driver-a", "Makefile"),
            ("driver-b", "tools/ci-check.sh"),
            ("driver-b", "vfio/patches/README"),
        ] {
            let (map, _) = layout(instance);
            let paths = TreeLayout::of(&map, true).note_paths(&[file.to_string()]);
            let picked: Vec<&str> = notes
                .iter()
                .filter(|n| !n.paths.iter().any(|p| p.trim() == "*"))
                .filter(|n| n.match_reason(&paths, &Default::default()).is_some())
                .map(|n| n.title.as_str())
                .collect();
            assert!(picked.is_empty(), "{instance} {file}: {picked:?}");
        }
    }
}
