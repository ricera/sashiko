# Design: Kernel paths for an out-of-tree driver's prompt selection

Status: built 2026-12-08 on port/v0.9.7 (§8 lists the commits and what
the build found); decisions D1-D5 as recommended (§7).
User request: items 1 (path map) and 2 (startup audit + regression test)
of the 2026-12-08 discussion.

## 1. Problem

Upstream 0.9 picks two kinds of prompt material per patch by the files it
touches, and both are written in kernel paths:

| Selection | Keyed by | Out-of-tree guard today |
| --- | --- | --- |
| Maintainer notes (`projects/linux/prompts/maintainers/*.md`) | MAINTAINERS-style path patterns, or symbol prefixes, or `*` | none |
| Code notes, file units (`notes/<set>/`) | kernel file paths | off when a `kind = "kernel"` reference is attached (`KernelTree::is_reviewed_tree`) |
| Code notes, symbol units | kernel symbols the diff uses | none needed |

On the deployed driver trees a note's kernel pattern is matched against
the driver's own layout:

| Tree | Note | Pattern | Matches | Right? |
| --- | --- | --- | --- | --- |
| driver-a | rdma.md | `rdma/` | every file under `rdma/` | intended (the user added it upstream, c756426e1148), but also hits `rdma/test-res/` (userspace test harness) |
| driver-a, driver-b | build.md | `tools/` | CI, packaging and release scripts | no: kernel tool policy (changes.rst versions, "no leak reports in one-shot generators") suppresses findings |
| driver-a, driver-b | build.md | `Makefile`, `Kbuild`, `*/Makefile`, `*/Kbuild` | build glue | partly |

Nothing stops an upstream rebase from adding a pattern that lands on a
driver directory, and a driver tree that grows kernel-like directories
(`include/`, `scripts/`, `drivers/`) starts matching notes written for
the kernel. The code-notes guard rests on one settings entry: an instance
whose kernel reference is dropped treats driver paths as kernel paths.

## 2. Goals and non-goals

Goals:
- G1. On an out-of-tree tree, path-keyed selection only ever sees kernel
  paths the operator mapped: the place the same code has in the kernel.
  A note then applies exactly as it would to that code in-tree.
- G2. A file with no mapping matches no path pattern (it is still
  reviewed; symbol and `*` matches are unaffected).
- G3. An out-of-tree tree without a map gets no path-keyed notes, rather
  than notes chosen by accident, and says so at startup.
- G4. Changes in what applies are visible: a startup audit logs it, and a
  test pins the deployed layouts so an upstream rebase that changes the
  selection fails a check instead of silently changing reviews.
- G5. In-tree instances (kernel-fork) are byte for byte unchanged.

Non-goals:
- MAINTAINERS attribution for access control (`maintainers::sections_for_diff`):
  it decides who may read transcripts, not what the model reads, and a
  guessed owner is worse than none (its own doc says so). Unchanged.
- Baseline selection, ignore_files, review reuse: driver paths are right
  there. Unchanged.
- Other projects' notes (qemu, zephyr, gcc...): they review their own
  trees. Unchanged.
- Editing upstream's notes. (A later upstream contribution could drop
  OOT-only entries like `rdma/` once a map exists; not part of this.)

## 3. Design

### 3.1 The map (settings)

```toml
[git.kernel_paths]
# driver path (prefix ending "/", or exact file) = kernel path
"eth/ionic/" = "drivers/net/ethernet/pensando/ionic/"
"rdma/drv/ionic/uapi/rdma/" = "include/uapi/rdma/"
"rdma/drv/ionic/" = "drivers/infiniband/hw/ionic/"
```

- Longest matching key wins, so the uapi entry beats `rdma/drv/ionic/`.
- A directory key maps to a directory value and a file key to a file
  value; relative paths only, no `..`, no leading `/`. Checked when
  Settings load; a bad entry refuses to start, naming it.
- An empty value excludes a subtree that a shorter key would map
  (`"vfio/patches/" = ""`).
- Typed: `KernelPathMap` (sorted, validated), `KernelPath` newtype for a
  translated path, so a driver path can't be passed where a kernel path
  is expected.
- Read by the daemon and the worker from the same Settings.toml, like
  `[[git.references]]`.

### 3.2 Out-of-tree mode

A tree is out-of-tree when it has a map **or** a `kind = "kernel"`
reference. Two signals, so losing one (the reference) no longer flips a
driver into "its paths are kernel paths". Disagreement (map but no kernel
reference) is allowed and warned at startup.

### 3.3 Maintainer notes

`select_maintainer_notes` gets the tree's mode:
- in-tree: as today;
- out-of-tree with a map: path patterns are matched against the
  translated paths of the diff's files; unmapped files are dropped from
  path matching;
- out-of-tree without a map: path patterns are not matched at all.

In every mode `paths = ["*"]` (General) applies and symbol patterns match
as today. The review map's `prompts.maintainer_notes` gains, per note,
why it applied (`path drivers/infiniband/hw/ionic/ionic_ibdev.c` from
`rdma/drv/ionic/ionic_ibdev.c`, `symbol mutex_lock`, `all patches`), so a
reader of the page can see the reason. (Small UI change: hover on the tag.)

### 3.4 Code notes

File units stay off for out-of-tree trees, map or not (decision D2): a
code-notes unit is a set of facts verified against the kernel's own copy
of those files at the set's revision. The driver's copy differs (kcompat
shims, features ahead of or behind mainline), so in-tree facts could be
wrong for it. Symbol units are unchanged. The map is ready for enabling
file units later if wanted.

### 3.5 Startup audit (G3, G4)

When the daemon starts (and `sashiko review` with `--verbose`), for an
out-of-tree tree, one block in the log:

- WARN: out-of-tree without `[git.kernel_paths]`: path-keyed maintainer
  notes are off.
- WARN: a map value that does not exist in mainline at the revision the
  bundle's newest code-notes set was built from (v7.3, c03c1a14), looked up
  in the kernel reference's repository (typo, or a path mainline moved
  since the map was written). Not checked at the reference's pin: the map
  is in mainline's coordinates (§3.6), and an old reference lacks most
  targets (v5.15 has 1 of 9). When the repository lacks that revision (a
  shallow clone of an old kernel), the check is skipped with an INFO line.
- WARN: the kernel reference is older than every code-notes set, so code
  notes are off for this instance (§3.7).
- WARN: a top-level directory of the tree at HEAD holding `.c`/`.h` files
  that no key maps (new driver directory the map forgot).
- INFO: per maintainer note, the mapped directories its path patterns can
  match (`RDMA User ABI: rdma/drv/ionic/ (drivers/infiniband/),
  rdma/drv/ionic/uapi/rdma/ (include/uapi/rdma/)`).

It never refuses to start: it reports.

### 3.6 Kernel versions

The map is independent of the kernel reference's version. Maintainer notes
ship in Sashiko's prompt bundle and are written in mainline's paths as of
the Sashiko release (`drivers/infiniband/`), whatever kernel the instance
builds against; path matching compares strings and never reads the
reference tree. The map therefore translates a driver path into mainline's
layout, the coordinates the notes use, and a v5.15 reference leaves both
the map and the selection unchanged.

When each mapped target appeared in mainline (one instance has at most one
kernel reference, an upstream rule):

| Target | First in | In v5.15 |
| --- | --- | --- |
| drivers/net/ethernet/pensando/ionic | v5.4 | yes |
| drivers/net/ethernet/amd/pds_core, include/linux/pds | v6.4 | no |
| drivers/vdpa/pds | v6.5 | no |
| drivers/vfio/pci/pds | v6.6 | no |
| drivers/fwctl/pds, include/uapi/fwctl | v6.15 | no |
| drivers/infiniband/hw/ionic, include/uapi/rdma/ionic-abi.h | v6.18 | no |

What can go stale is mainline moving a directory: a later upstream rebase
brings notes in the new layout, the map still names the old one, and the
audit (§3.5) reports the entry at startup. Note content written for current
mainline may name APIs an old kernel lacks; the map neither causes nor
fixes that, and it holds for any reference.

### 3.7 Code notes for an old reference (D5)

Upstream's `choose_set` takes the newest set whose revision is an ancestor
of the reference pin, else the oldest set. For a reference older than every
shipped set (v5.15 against sets 6.18 and 7.3) that fallback gives the
review 6.18's verified facts about kernel functions for a driver built
against 5.15, some of which do not hold there (renamed or changed APIs).
Changed: when no set is an ancestor of the pin, no code notes are used, and
the startup audit and the worker log say why. A reference at or after a
set's revision (the deployments: v7.3) is unchanged. Maintainer notes and
the map are unaffected. This is a change to upstream behaviour and a
candidate to send upstream.

### 3.8 Regression test (G4)

Fixtures in `tests/fixtures/kernel_path_map/`: file lists with a few
made-up names in each directory of the deployed trees, and their maps as
deployed. A test loads the real note bundle
(`projects/linux/prompts/maintainers`), runs the audit over each layout,
and pins which notes each map entry can reach by path, and that the audit
has nothing to warn about (every C source directory is mapped or
excluded). A second test checks that CI scripts, test harnesses, peer
memory and the root Makefile get no note by path. What was pinned:

| Note | driver-a entries | driver-b entries |
| --- | --- | --- |
| Networking Drivers | `eth/ionic/` | `core/` |
| Networking, BPF, and RDMA Fixes Policy | `eth/ionic/`, `rdma/drv/ionic/`, its uapi header | `core/` |
| RDMA User ABI | `rdma/drv/ionic/`, its uapi header | none |

An upstream note or matcher change that alters these rows fails the test; the
fix is to look at the new selection and update the pin, so a prompt
change reaches the drivers only on purpose. Plus unit tests of the map
(longest prefix, file keys, exclusions, validation errors) and of the
three modes.

## 4. Effect on `rdma/` (driver-a)

| driver-a files | Today | With the map |
| --- | --- | --- |
| `rdma/drv/ionic/*` (the RDMA driver) | RDMA User ABI via `rdma/` | RDMA User ABI via `drivers/infiniband/` (same result) |
| `rdma/drv/ionic/uapi/rdma/ionic-abi.h` | via `rdma/` | via `include/uapi/rdma/` (same result) |
| `rdma/drv/peermem/*` (peer memory, OOT only) | via `rdma/` | by path: only if mapped (D3); by symbol: still when it uses `ib_umem_*` and similar |
| `rdma/test-res/*` (userspace test harness) | via `rdma/` (wrong) | none by path |
| CI files under `rdma/drv/` | via `rdma/` | none |

So the driver keeps the RDMA note for exactly the code it is about;
the test harness and CI files stop getting it. The `rdma/` entry in
`rdma.md` matches nothing in a mapped tree (the kernel has no top-level
`rdma/`), so it becomes redundant for our instances but stays harmless,
and still serves an unmapped out-of-tree user upstream.

## 5. Deployment maps

As pinned in `tests/fixtures/kernel_path_map/*.toml`. Every directory
holding C sources is either mapped or excluded with an empty value, so
the startup audit has nothing to warn about; an excluded directory is a
deliberate "no kernel counterpart", not a forgotten one.

driver-a:
```toml
[git.kernel_paths]
"eth/ionic/" = "drivers/net/ethernet/pensando/ionic/"
"eth/ionic/tests/" = ""
"rdma/drv/ionic/uapi/rdma/" = "include/uapi/rdma/"
"rdma/drv/ionic/" = "drivers/infiniband/hw/ionic/"
"rdma/drv/peermem/" = ""
"rdma/test-res/" = ""
"mdev/" = ""
"mnet_uio_pdrv_genirq/" = ""
"tools/" = ""
```
driver-b (`fwctl/` is a backport of mainline's fwctl core, so mapping it
to `drivers/fwctl/` also places `fwctl/pds/`):
```toml
[git.kernel_paths]
"core/" = "drivers/net/ethernet/amd/pds_core/"
"vdpa/" = "drivers/vdpa/pds/"
"vfio/" = "drivers/vfio/pci/pds/"
"vfio/patches/" = ""
"fwctl/" = "drivers/fwctl/"
"include/linux/" = "include/linux/"
"include/uapi/fwctl/" = "include/uapi/fwctl/"
"test/" = ""
"vftest/" = ""
```
All kernel targets exist in v7.3. kernel-fork is a kernel tree: no map.

## 6. Commits

1. settings: map a driver tree's paths to the kernel's (`KernelPathMap`,
   validation, `[git.kernel_paths]`, configuration doc).
2. notes: choose maintainer notes by kernel paths in an out-of-tree tree
   (three modes; the out-of-tree signal from map or reference).
3. review map: say why each maintainer note applied (+ UI verifier).
4. daemon: audit an out-of-tree tree's path map at startup (§3.5).
4a. notes: use no code notes for a reference older than every set (§3.7).
5. tests: pin the notes the deployed driver layouts get.
6. docs/designs: this design, carried into designs/.

Verification as agreed: targeted tests + clippy per commit, UI verifier
for 3; one live check on the scratch daemon (no model spend: the
selection shows in the worker log before any model call, and a
`--no-ai` run).

## 7. Decisions (user, 2026-12-08)

All four as recommended:
- D1: no map -> path-keyed maintainer notes off, with a warning.
- D2: code-notes file units stay off for out-of-tree trees, map or not.
- D3: `rdma/drv/peermem/` unmapped (symbol matches only).
- D5: a kernel reference older than every code-notes set gets no code
  notes, with a warning (§3.7), instead of upstream's oldest-set fallback.
- D4: the drivers' root Makefile/Kbuild unmapped. Build System's rules are
  false-positive guards; its "changes.rst minimum tool versions, older
  tools need not be supported" rule is wrong for the out-of-tree build
  entry, which runs on distro build hosts with older toolchains. (The plan
  said the per-driver Kbuild files keep the note through the map; they do
  not, see §8.) Guidance for the
  out-of-tree build glue, if wanted, belongs in a note written for it.

The options as offered:

- D1. Out-of-tree without a map: path notes off (recommended, G3), or as
  today with a warning.
- D2. Code-notes file units for mapped trees: keep off (recommended,
  §3.4), or enable.
- D3. `rdma/drv/peermem/`: leave unmapped (symbols only, recommended:
  the kernel has no peer-memory code, so no kernel path is "where it
  lives"), or map it under `drivers/infiniband/` to keep the RDMA note
  by path.
- D4. Root `Makefile`/`Kbuild` of the driver repos: leave unmapped
  (recommended: OOT build glue, not Kbuild in the kernel's sense), or
  map them so Build System applies.

## 8. As built

Commits on port/v0.9.7:

| Commit | Subject |
| --- | --- |
| 14baef17968f | settings: map a driver tree's paths to the kernel's |
| 4a65a2c6d388 | notes: pick a driver's maintainer notes by its kernel paths |
| c3d4a598f28b | review map: say why each maintainer note applied |
| 39bdfe5c7124 | daemon: audit an out-of-tree tree's kernel path map at startup |
| c150e70142ec | notes: give a driver no code notes from a kernel newer than its own |
| 6643fe31142a | tests: pin the notes the deployed driver layouts get by path |

What the build found against the plan:
- The map adds notes the drivers never had. "Networking Drivers" (ethtool
  statistics, homebrew locking) and "Networking, BPF, and RDMA Fixes
  Policy" (when to ask for a Fixes: trailer) now apply to ionic's Ethernet
  and RDMA drivers and to pds_core, because their kernel paths are under
  `drivers/net/` and `drivers/infiniband/`. Before, the drivers' own paths
  never matched those patterns. This is G1 working: they get what the same
  code gets in-tree.
- Build System reaches no driver file. Upstream's matcher reads note
  patterns with MAINTAINERS semantics, where `*/Kbuild` and `*/Makefile`
  cover one directory level (`arch/Kbuild`), so ionic's own Kbuild is not
  covered in the kernel either. The plan's estimate used looser globs.
- Directories with no kernel counterpart are excluded explicitly (§5), so
  the audit's "uncovered sources" warning means a directory nobody has
  decided about.
- Excluding a directory with an empty value doubles as "decided", which
  the plan did not spell out; the configuration doc says so.

## Feynman Summary

Sashiko gives the reviewer short notes about kernel areas, and picks them
by the file paths a patch touches, assuming those are kernel paths. A
driver repo has its own layout, so today a note can match by coincidence:
the build-system note fires on the driver's CI scripts in `tools/`. The
fix is a small per-instance table that says where each driver directory
lives in the kernel (`eth/ionic/` is `drivers/net/ethernet/pensando/ionic/`).
Notes are then chosen as if the code were in the kernel, files with no
entry match nothing, and a driver without a table gets no path-based
notes at all. The daemon prints what the table does at startup, and a
test pins today's choices so a future upstream change can't alter them
unnoticed. The RDMA note keeps applying to the RDMA driver itself, and
stops applying to its test harness and CI files.
