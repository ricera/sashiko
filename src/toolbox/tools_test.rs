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

#[cfg(test)]
mod tests {
    use crate::toolbox::ToolBox;
    use serde_json::json;
    use std::path::PathBuf;
    use tokio::runtime::Runtime;

    /// The number of lines in a page git_show returns for a line range.
    ///
    /// Not str::lines: the page is its lines joined with '\n', so one that
    /// ends on a blank line ends in '\n', and lines() does not count a blank
    /// last line. These tests page through this repository's own README, so
    /// which line is blank changes with every edit to it.
    fn page_line_count(page: &str) -> usize {
        page.split('\n').count()
    }

    fn get_test_paths() -> PathBuf {
        // Use current repo as the test repo
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap())
    }

    #[test]
    fn test_virtualize_ref() {
        let mut toolbox = ToolBox::new(PathBuf::from("."));

        // Without virtual HEAD, should return original
        assert_eq!(toolbox.virtualize_ref("HEAD"), "HEAD");
        assert_eq!(toolbox.virtualize_ref("HEAD~1"), "HEAD~1");
        assert_eq!(toolbox.virtualize_ref("origin/HEAD"), "origin/HEAD");

        // Set virtual HEAD
        toolbox.set_virtual_head("abc123e".to_string());

        // Replacements
        assert_eq!(toolbox.virtualize_ref("HEAD"), "abc123e");
        assert_eq!(toolbox.virtualize_ref("HEAD~1"), "abc123e~1");
        assert_eq!(toolbox.virtualize_ref("HEAD^"), "abc123e^");
        assert_eq!(toolbox.virtualize_ref("def4567..HEAD"), "def4567..abc123e");
        assert_eq!(toolbox.virtualize_ref("HEAD..def4567"), "abc123e..def4567");
        assert_eq!(toolbox.virtualize_ref("HEAD:file.c"), "abc123e:file.c");

        // Non-replacements
        assert_eq!(toolbox.virtualize_ref("origin/HEAD"), "origin/HEAD");
        assert_eq!(toolbox.virtualize_ref("origin/HEAD~1"), "origin/HEAD~1");
        assert_eq!(
            toolbox.virtualize_ref("refs/remotes/origin/HEAD"),
            "refs/remotes/origin/HEAD"
        );
        assert_eq!(toolbox.virtualize_ref("FOREHEAD"), "FOREHEAD");
        assert_eq!(toolbox.virtualize_ref("my-HEAD-branch"), "my-HEAD-branch");
        assert_eq!(toolbox.virtualize_ref("HEAD-fixes"), "HEAD-fixes");
    }

    #[test]
    fn test_git_ls_linux() {
        let linux_path = get_test_paths();
        let toolbox = ToolBox::new(linux_path);
        let rt = Runtime::new().unwrap();

        let args = json!({ "revision": "HEAD", "path": "." });
        let result = rt.block_on(toolbox.call("git_ls", args)).unwrap();
        let text = result.as_str().unwrap();
        let entries: Vec<&str> = text.lines().collect();

        assert!(entries.contains(&"README.md"));
        assert!(entries.contains(&"Cargo.toml"));
        assert!(entries.contains(&"src/"));
    }

    #[test]
    fn test_read_files_linux_readme() {
        let linux_path = get_test_paths();
        let toolbox = ToolBox::new(linux_path);
        let rt = Runtime::new().unwrap();

        let args = json!({
            "revision": "HEAD",
            "files": [
                { "path": "README.md", "start_line": 1, "end_line": 5 }
            ]
        });
        let result = rt.block_on(toolbox.call("git_read_files", args)).unwrap();
        let content = result.as_str().unwrap();

        assert!(content.starts_with("=== README.md (lines 1-5 of "));
        assert!(content.contains("\n1: "));
        assert!(content.contains("\n5: "));
        assert!(content.contains("Sashiko"));
    }

    #[test]
    fn test_git_log() {
        let linux_path = get_test_paths();
        let toolbox = ToolBox::new(linux_path);
        let rt = Runtime::new().unwrap();

        let args = json!({ "range": "HEAD", "limit": 1 });
        let result = rt.block_on(toolbox.call("git_log", args)).unwrap();
        let output = result.as_str().unwrap();

        assert!(output.contains("commit"));
        assert!(output.contains("Author:"));
    }

    #[test]
    fn test_git_find_files_and_git_diff_plain_text() {
        let linux_path = get_test_paths();
        let toolbox = ToolBox::new(linux_path);
        let rt = Runtime::new().unwrap();

        let find_res = rt
            .block_on(toolbox.call(
                "git_find_files",
                json!({ "revision": "HEAD", "pattern": "*.rs", "path": "src/toolbox" }),
            ))
            .unwrap();
        let find_text = find_res.as_str().unwrap();
        assert!(find_text.starts_with("Found "));
        assert!(find_text.contains("src/toolbox/mod.rs"));

        let empty_diff = rt
            .block_on(toolbox.call(
                "git_diff",
                json!({ "base_revision": "HEAD", "target_revision": "HEAD" }),
            ))
            .unwrap();
        assert_eq!(empty_diff.as_str().unwrap(), "No differences found.");
    }

    #[test]
    fn test_git_show_head() {
        let linux_path = get_test_paths();
        let toolbox = ToolBox::new(linux_path);
        let rt = Runtime::new().unwrap();

        let args = json!({ "object": "HEAD" });
        let result = rt.block_on(toolbox.call("git_show", args)).unwrap();
        let content = result.as_str().unwrap();

        assert!(content.contains("commit"));
        assert!(content.contains("Author:"));
    }

    fn setup_test_repo() -> (tempfile::TempDir, PathBuf) {
        let temp_dir = tempfile::tempdir().unwrap();
        let repo_path = temp_dir.path().to_path_buf();

        let run_git = |args: &[&str]| {
            let status = crate::git_cmd::in_dir(&repo_path)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success());
        };

        run_git(&["init"]);
        run_git(&["config", "user.name", "Test User"]);
        run_git(&["config", "user.email", "test@example.com"]);
        run_git(&["commit", "--allow-empty", "-m", "Initial commit"]);
        run_git(&["commit", "--allow-empty", "-m", "Second commit"]);

        (temp_dir, repo_path)
    }

    #[test]
    fn test_git_show_virtual_head() {
        let (_temp_dir, repo_path) = setup_test_repo();
        let mut toolbox = ToolBox::new(repo_path.clone());
        let rt = Runtime::new().unwrap();

        // Resolve actual HEAD~1 SHA
        let output = crate::git_cmd::in_dir(&repo_path)
            .args(["rev-parse", "HEAD~1"])
            .output()
            .unwrap();
        let head_minus_1 = String::from_utf8(output.stdout).unwrap().trim().to_string();

        // Set virtual HEAD to HEAD~1
        toolbox.set_virtual_head(head_minus_1.clone());

        // Call git_show with "HEAD"
        let args = json!({ "object": "HEAD" });
        let result = rt.block_on(toolbox.call("git_show", args)).unwrap();
        let content = result.as_str().unwrap();

        // The content should match the commit info of HEAD~1 (which is head_minus_1)
        assert!(content.contains(&head_minus_1));

        // It should NOT contain the current HEAD SHA
        let output_current = crate::git_cmd::in_dir(&repo_path)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        let current_head = String::from_utf8(output_current.stdout)
            .unwrap()
            .trim()
            .to_string();
        assert!(!content.contains(&current_head));
    }
    #[test]
    fn test_git_show_file_full() {
        let linux_path = get_test_paths();
        let toolbox = ToolBox::new(linux_path);
        let rt = Runtime::new().unwrap();

        let args = json!({ "object": "HEAD:README.md" });
        let result = rt.block_on(toolbox.call("git_show", args)).unwrap();
        let content = result.as_str().unwrap();

        assert!(content.starts_with("=== HEAD:README.md (lines 1-"));
        assert!(content.contains("\n1: "));
        assert!(content.contains("Sashiko"));
    }

    #[test]
    fn test_git_show_file_range() {
        let linux_path = get_test_paths();
        let toolbox = ToolBox::new(linux_path);
        let rt = Runtime::new().unwrap();

        let args = json!({
            "object": "HEAD:README.md",
            "start_line": 1,
            "end_line": 5
        });
        let result = rt.block_on(toolbox.call("git_show", args)).unwrap();
        let content = result.as_str().unwrap();
        let (header, body) = content.split_once('\n').unwrap();

        assert!(header.starts_with("=== HEAD:README.md (lines 1-5 of "));
        let lines_count = page_line_count(body);
        assert_eq!(lines_count, 5);
        assert!(body.starts_with("1: "));
    }

    #[test]
    fn test_git_show_file_default_limit() {
        let linux_path = get_test_paths();
        let toolbox = ToolBox::new(linux_path);
        let rt = Runtime::new().unwrap();

        let args = json!({
            "object": "HEAD:README.md",
            "start_line": 10
        });
        let result = rt.block_on(toolbox.call("git_show", args)).unwrap();
        let content = result.as_str().unwrap();
        let (header, body) = content.split_once('\n').unwrap();

        assert!(header.starts_with("=== HEAD:README.md (lines 10-110 of "));
        let lines_count = page_line_count(body);
        assert_eq!(lines_count, 101); // 10 to 110 inclusive is 101 lines
        assert!(body.starts_with("10: "));
    }

    #[test]
    fn test_git_show_raw_caching() {
        let linux_path = get_test_paths();
        let toolbox = ToolBox::new(linux_path);
        let rt = Runtime::new().unwrap();

        // Clear/initialize cache check
        assert!(toolbox.cache.read().unwrap().is_empty());

        // 1. Read subrange lines 1-5
        let args1 = json!({
            "object": "HEAD:README.md",
            "start_line": 1,
            "end_line": 5
        });
        let result1 = rt.block_on(toolbox.call("git_show", args1)).unwrap();
        assert!(
            result1
                .as_str()
                .unwrap()
                .starts_with("=== HEAD:README.md (lines 1-5 of ")
        );

        // Verify raw cache was populated
        // The repository is part of the key; see the comment on `raw_key` in
        // git_show.rs for why.
        let raw_key = "git_show_raw:Review:HEAD:README.md:false:None";
        {
            let cache = toolbox.cache.read().unwrap();
            assert!(cache.contains_key(raw_key), "Raw key should be cached");
            assert!(
                cache
                    .get(raw_key)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .contains("Sashiko")
            );
        }

        // 2. Read different subrange lines 10-15 of the same file
        let args2 = json!({
            "object": "HEAD:README.md",
            "start_line": 10,
            "end_line": 15
        });
        let result2 = rt.block_on(toolbox.call("git_show", args2)).unwrap();
        assert!(
            result2
                .as_str()
                .unwrap()
                .starts_with("=== HEAD:README.md (lines 10-15 of ")
        );

        // Verify that no extra git_show raw keys were created
        {
            let cache = toolbox.cache.read().unwrap();
            // There should be exactly 3 keys:
            // 1. git_show:{"end_line":5,"object":"HEAD:README.md","start_line":1}
            // 2. git_show_raw:Review:HEAD:README.md:false:None
            // 3. git_show:{"end_line":15,"object":"HEAD:README.md","start_line":10}
            assert_eq!(cache.len(), 3);
        }
    }

    #[test]
    fn test_git_blame_readme() {
        let linux_path = get_test_paths();
        let toolbox = ToolBox::new(linux_path);
        let rt = Runtime::new().unwrap();

        let args =
            json!({ "revision": "HEAD", "path": "README.md", "start_line": 1, "end_line": 3 });
        let result = rt.block_on(toolbox.call("git_blame", args)).unwrap();
        let content = result.as_str().unwrap();

        assert!(content.starts_with("=== README.md blame (lines 1-3 of 3) ==="));
        assert_eq!(content.lines().count(), 4);
    }

    #[test]
    fn test_git_blame_truncation() {
        let linux_path = get_test_paths();
        let toolbox = ToolBox::new(linux_path);
        let rt = Runtime::new().unwrap();

        let args = json!({
            "revision": "HEAD",
            "path": "src/worker/prompts.rs",
            "start_line": 1,
            "end_line": 3000
        });
        let result = rt.block_on(toolbox.call("git_blame", args)).unwrap();
        let text = result.as_str().unwrap();
        let lines: Vec<&str> = text.lines().collect();

        let header = lines[0];
        let footer = *lines.last().unwrap();
        assert!(header.starts_with("=== src/worker/prompts.rs blame (lines 1-"));
        assert!(footer.starts_with("[Truncated: "));

        // Parse end_idx from "=== src/worker/prompts.rs blame (lines 1-<end_idx> of ..."
        let after_prefix = header
            .strip_prefix("=== src/worker/prompts.rs blame (lines 1-")
            .unwrap();
        let end_idx: usize = after_prefix
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();

        // Total lines = 1 header + end_idx blame lines + 1 Truncator warning + 1 continuation footer.
        assert!(lines.len() < 2400, "Blame was not truncated!");
        assert_eq!(lines.len(), end_idx + 3);
        assert!(footer.contains(&format!("start_line={}", end_idx + 1)));
    }

    #[test]
    fn test_git_grep_relative_path() {
        let linux_path = get_test_paths();
        let toolbox = ToolBox::new(linux_path);
        let rt = Runtime::new().unwrap();

        // Search for "Sashiko" which should be in README.md
        let args = json!({
            "revision": "HEAD",
            "pattern": "Sashiko",
            "path": "README.md"
        });

        let result = rt.block_on(toolbox.call("git_grep", args)).unwrap();
        let content = result.as_str().unwrap();

        assert!(!content.is_empty());
        for line in content.lines() {
            assert!(
                !line.starts_with('/'),
                "Line starts with absolute path: {}",
                line
            );
        }

        assert!(content.contains("README.md") || content.contains("./README.md"));
    }

    #[test]
    fn test_git_grep_hyphen_pattern() {
        let linux_path = get_test_paths();
        let toolbox = ToolBox::new(linux_path);
        let rt = Runtime::new().unwrap();

        // Search for a pattern starting with a hyphen (e.g. "-ETIMEDOUT" or "--")
        let args = json!({
            "revision": "HEAD",
            "pattern": "-ETIMEDOUT",
            "path": "src/"
        });

        let result = rt.block_on(toolbox.call("git_grep", args)).unwrap();
        let text = result.as_str().unwrap();
        assert!(!text.starts_with("Error:"), "unexpected grep error: {text}");
    }

    #[test]
    fn test_git_grep_function_context() {
        let temp_dir = tempfile::tempdir().unwrap();
        let repo_path = temp_dir.path().to_path_buf();

        let run_git = |args: &[&str]| {
            let status = crate::git_cmd::in_dir(&repo_path)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success());
        };

        run_git(&["init"]);
        run_git(&["config", "user.name", "Test User"]);
        run_git(&["config", "user.email", "test@example.com"]);
        std::fs::write(
            repo_path.join("sample.c"),
            "int helper(void)\n{\n    return 1;\n}\n\nint target_caller(int arg)\n{\n    int x = arg + 1;\n    if (x > 10)\n        return special_sink(x);\n    return 0;\n}\n",
        )
        .unwrap();
        run_git(&["add", "sample.c"]);
        run_git(&["commit", "-m", "Add sample.c"]);

        let toolbox = ToolBox::new(repo_path);
        let rt = Runtime::new().unwrap();

        let res = rt
            .block_on(toolbox.call(
                "git_grep",
                json!({
                    "revision": "HEAD",
                    "pattern": "special_sink",
                    "function_context": true
                }),
            ))
            .unwrap();
        let text = res.as_str().unwrap();
        assert!(text.contains("[file: sample.c]"));
        assert!(text.contains("6=int target_caller(int arg)"));
        assert!(text.contains("10:        return special_sink(x);"));
        assert!(!text.contains("int helper(void)"));

        // Verify normalize_args cache-key parity for default function_context=false
        let before = toolbox.cache.read().unwrap().len();
        let _ = rt
            .block_on(toolbox.call(
                "git_grep",
                json!({ "revision": "HEAD", "pattern": "special_sink" }),
            ))
            .unwrap();
        let after_one = toolbox.cache.read().unwrap().len();
        assert_eq!(after_one, before + 1);
        let _ = rt
            .block_on(toolbox.call(
                "git_grep",
                json!({
                    "revision": "HEAD",
                    "pattern": "special_sink",
                    "context_lines": 0,
                    "function_context": false,
                    "count_only": false,
                    "is_literal": false
                }),
            ))
            .unwrap();
        assert_eq!(toolbox.cache.read().unwrap().len(), after_one);
    }

    #[test]
    fn test_git_grep_invalid_revision() {
        let linux_path = get_test_paths();
        let toolbox = ToolBox::new(linux_path);
        let rt = Runtime::new().unwrap();

        let args = json!({
            "revision": "--invalid-option",
            "pattern": "foo"
        });

        let result = rt.block_on(toolbox.call("git_grep", args));
        assert!(result.is_err());
    }

    #[test]
    fn test_git_read_files_truncation() {
        let linux_path = get_test_paths();
        let toolbox = ToolBox::new(linux_path);
        let rt = Runtime::new().unwrap();

        let args = json!({
            "revision": "HEAD",
            "files": [
                { "path": "Cargo.lock" }
            ]
        });

        let result = rt.block_on(toolbox.call("git_read_files", args)).unwrap();
        let text = result.as_str().unwrap();
        let lines: Vec<&str> = text.lines().collect();

        let header = lines[0];
        let footer = *lines.last().unwrap();
        assert!(header.starts_with("=== Cargo.lock (lines 1-"));
        assert!(footer.starts_with("[Truncated: lines 1-"));

        let after_prefix = header.strip_prefix("=== Cargo.lock (lines 1-").unwrap();
        let end_idx: usize = after_prefix
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();

        // 1 header + end_idx numbered lines + 1 Truncator warning + 1 continuation footer.
        assert!(lines.len() < 3200, "Content was not truncated!");
        assert_eq!(lines.len(), end_idx + 3);
        assert!(lines[1].starts_with("1: "));
        assert!(lines[end_idx].starts_with(&format!("{end_idx}: ")));
        assert!(footer.contains(&format!("start_line={}", end_idx + 1)));
    }

    #[test]
    fn test_git_show_truncation() {
        let linux_path = get_test_paths();
        let toolbox = ToolBox::new(linux_path);
        let rt = Runtime::new().unwrap();

        let args = json!({
            "object": "HEAD:Cargo.lock",
            "start_line": 1,
            "end_line": 4000
        });

        let result = rt.block_on(toolbox.call("git_show", args)).unwrap();
        let text = result.as_str().unwrap();
        let lines: Vec<&str> = text.lines().collect();

        let header = lines[0];
        let footer = *lines.last().unwrap();
        assert!(header.starts_with("=== HEAD:Cargo.lock (lines 1-"));
        assert!(footer.starts_with("[Truncated: lines 1-"));

        let after_prefix = header
            .strip_prefix("=== HEAD:Cargo.lock (lines 1-")
            .unwrap();
        let end_idx: usize = after_prefix
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();

        assert!(lines.len() < 3200, "Content was not truncated!");
        assert_eq!(lines.len(), end_idx + 3);
        assert!(footer.contains(&format!("start_line={}", end_idx + 1)));
    }

    #[test]
    fn test_git_read_files_empty_file_with_range() {
        // Regression: reading a file that is empty at the revision with an
        // explicit line range must not panic. total_lines is 0 for such a
        // file, and the bounds clamp used to invert (lower 1 > upper 0).
        let temp_dir = tempfile::tempdir().unwrap();
        let repo_path = temp_dir.path().to_path_buf();

        let run_git = |args: &[&str]| {
            let status = crate::git_cmd::in_dir(&repo_path)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success());
        };

        run_git(&["init"]);
        run_git(&["config", "user.name", "Test User"]);
        run_git(&["config", "user.email", "test@example.com"]);
        std::fs::write(repo_path.join("empty.txt"), "").unwrap();
        run_git(&["add", "empty.txt"]);
        run_git(&["commit", "-m", "Add empty file"]);

        let toolbox = ToolBox::new(repo_path);
        let rt = Runtime::new().unwrap();

        let args = json!({
            "revision": "HEAD",
            "files": [
                { "path": "empty.txt", "start_line": 1, "end_line": 5 }
            ]
        });
        let result = rt.block_on(toolbox.call("git_read_files", args)).unwrap();
        assert_eq!(
            result.as_str().unwrap(),
            "=== empty.txt (empty, 0 lines) ==="
        );
    }

    #[test]
    fn test_git_read_files_with_float_line_ranges() {
        let linux_path = get_test_paths();
        let toolbox = ToolBox::new(linux_path);
        let rt = Runtime::new().unwrap();

        let args = json!({
            "revision": "HEAD",
            "files": [
                {
                    "path": "README.md",
                    "start_line": 3.0,
                    "end_line": 6.0
                }
            ]
        });

        let result = rt.block_on(toolbox.call("git_read_files", args)).unwrap();
        let text = result.as_str().unwrap();
        assert!(text.starts_with("=== README.md (lines 3-6 of "));
        assert!(text.contains("\n3: "));
        assert!(text.contains("\n6: "));
    }

    #[test]
    fn test_git_tools_reject_invalid_paths() {
        let linux_path = get_test_paths();
        let toolbox = ToolBox::new(linux_path);
        let rt = Runtime::new().unwrap();

        for bad_path in ["../outside", "/etc/passwd"] {
            // 1. git_blame
            let res = rt.block_on(
                toolbox.call("git_blame", json!({ "revision": "HEAD", "path": bad_path })),
            );
            assert!(res.is_err(), "git_blame should reject {bad_path}");

            // 2. git_diff
            let res = rt.block_on(toolbox.call(
                "git_diff",
                json!({
                    "base_revision": "HEAD~1",
                    "target_revision": "HEAD",
                    "paths": [bad_path]
                }),
            ));
            assert!(res.is_err(), "git_diff should reject {bad_path}");

            // 3. git_find_files
            let res = rt.block_on(toolbox.call(
                "git_find_files",
                json!({
                    "revision": "HEAD",
                    "pattern": "*",
                    "path": bad_path
                }),
            ));
            assert!(res.is_err(), "git_find_files should reject {bad_path}");

            // 4. git_grep
            let res = rt.block_on(toolbox.call(
                "git_grep",
                json!({
                    "revision": "HEAD",
                    "pattern": "Sashiko",
                    "path": bad_path
                }),
            ));
            assert!(res.is_err(), "git_grep should reject {bad_path}");

            // 5. git_ls
            let res = rt
                .block_on(toolbox.call("git_ls", json!({ "revision": "HEAD", "path": bad_path })));
            assert!(res.is_err(), "git_ls should reject {bad_path}");

            // 6. git_read_files
            let res = rt
                .block_on(toolbox.call(
                    "git_read_files",
                    json!({
                        "revision": "HEAD",
                        "files": [{ "path": bad_path }]
                    }),
                ))
                .unwrap();
            let file_text = res.as_str().unwrap();
            assert!(
                file_text.contains(": ERROR:"),
                "git_read_files should report error for {bad_path}: {file_text}"
            );

            // 7a. git_show with object rev:path
            let res = rt.block_on(
                toolbox.call("git_show", json!({ "object": format!("HEAD:{bad_path}") })),
            );
            assert!(res.is_err(), "git_show object should reject {bad_path}");

            // 7b. git_show with paths filter
            let res = rt.block_on(
                toolbox.call("git_show", json!({ "object": "HEAD", "paths": [bad_path] })),
            );
            assert!(res.is_err(), "git_show paths should reject {bad_path}");

            // 8a. git_log with paths filter
            let res = rt
                .block_on(toolbox.call("git_log", json!({ "range": "HEAD", "paths": [bad_path] })));
            assert!(res.is_err(), "git_log paths should reject {bad_path}");

            // 8b. git_log with line_range path
            let res = rt.block_on(toolbox.call(
                "git_log",
                json!({
                    "range": "HEAD",
                    "line_range": { "path": bad_path, "start_line": 1, "end_line": 5 }
                }),
            ));
            assert!(res.is_err(), "git_log line_range should reject {bad_path}");
        }
    }

    #[test]
    fn test_git_tools_historical_deleted_paths() {
        let temp_dir = tempfile::tempdir().unwrap();
        let repo_path = temp_dir.path().to_path_buf();

        let run_git = |args: &[&str]| {
            let status = crate::git_cmd::in_dir(&repo_path)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success());
        };

        run_git(&["init"]);
        run_git(&["config", "user.name", "Test User"]);
        run_git(&["config", "user.email", "test@example.com"]);

        let nested_dir = repo_path.join("deleted_dir/sub");
        std::fs::create_dir_all(&nested_dir).unwrap();
        std::fs::write(
            nested_dir.join("file.c"),
            "int old_func(void) { return 42; }\n",
        )
        .unwrap();
        run_git(&["add", "deleted_dir/sub/file.c"]);
        run_git(&["commit", "-m", "Add nested file"]);

        run_git(&["rm", "-r", "deleted_dir"]);
        std::fs::write(repo_path.join("keep.c"), "int keep(void) { return 0; }\n").unwrap();
        run_git(&["add", "keep.c"]);
        run_git(&["commit", "-m", "Remove nested dir"]);

        assert!(!repo_path.join("deleted_dir").exists());

        let toolbox = ToolBox::new(repo_path);
        let rt = Runtime::new().unwrap();

        // git_read_files on historical deleted path in HEAD~1
        let read_res = rt
            .block_on(toolbox.call(
                "git_read_files",
                json!({
                    "revision": "HEAD~1",
                    "files": [{ "path": "deleted_dir/sub/file.c" }]
                }),
            ))
            .unwrap();
        assert!(read_res.as_str().unwrap().contains("1: int old_func"));

        // git_show on historical deleted path in HEAD~1
        let show_res = rt
            .block_on(toolbox.call(
                "git_show",
                json!({ "object": "HEAD~1:deleted_dir/sub/file.c" }),
            ))
            .unwrap();
        assert!(show_res.as_str().unwrap().contains("1: int old_func"));

        // git_log on historical deleted path finds both addition and deletion commits
        let log_res = rt
            .block_on(toolbox.call(
                "git_log",
                json!({
                    "range": "HEAD",
                    "paths": ["deleted_dir/sub/file.c"],
                    "oneline": true
                }),
            ))
            .unwrap();
        let log_text = log_res.as_str().unwrap();
        assert!(log_text.contains("Add nested file"));
        assert!(log_text.contains("Remove nested dir"));
    }

    #[test]
    fn test_git_log_paths_line_range_and_pickaxe() {
        let temp_dir = tempfile::tempdir().unwrap();
        let repo_path = temp_dir.path().to_path_buf();

        let run_git = |args: &[&str]| {
            let status = crate::git_cmd::in_dir(&repo_path)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success());
        };

        run_git(&["init"]);
        run_git(&["config", "user.name", "Test User"]);
        run_git(&["config", "user.email", "test@example.com"]);

        std::fs::write(
            repo_path.join("alpha.c"),
            "int compute_val(int x)\n{\n    return x + 1;\n}\n",
        )
        .unwrap();
        std::fs::write(repo_path.join("beta.c"), "int beta(void) { return 0; }\n").unwrap();
        run_git(&["add", "alpha.c", "beta.c"]);
        run_git(&["commit", "-m", "Add alpha and beta"]);

        std::fs::write(
            repo_path.join("alpha.c"),
            "int compute_val(int x)\n{\n    if (x < 0)\n        return -EINVAL;\n    return x + 2;\n}\n",
        )
        .unwrap();
        run_git(&["add", "alpha.c"]);
        run_git(&["commit", "-m", "Handle negative input in compute_val"]);

        std::fs::write(repo_path.join("beta.c"), "int beta(void) { return 99; }\n").unwrap();
        run_git(&["add", "beta.c"]);
        run_git(&["commit", "-m", "Update beta return value"]);

        let toolbox = ToolBox::new(repo_path);
        let rt = Runtime::new().unwrap();

        // 1. Path filtering isolates alpha.c commits from beta-only commits
        let by_path = rt
            .block_on(toolbox.call(
                "git_log",
                json!({ "range": "HEAD", "paths": ["alpha.c"], "oneline": true }),
            ))
            .unwrap();
        let by_path_text = by_path.as_str().unwrap();
        assert!(by_path_text.contains("Handle negative input in compute_val"));
        assert!(!by_path_text.contains("Update beta return value"));

        // 2. Pickaxe (-S) with a leading hyphen ("-EINVAL") must not be parsed as a git flag
        let pickaxe_s = rt
            .block_on(toolbox.call(
                "git_log",
                json!({ "range": "HEAD", "pickaxe": "-EINVAL", "oneline": true }),
            ))
            .unwrap();
        let pickaxe_s_text = pickaxe_s.as_str().unwrap();
        assert!(pickaxe_s_text.contains("Handle negative input in compute_val"));
        assert!(!pickaxe_s_text.contains("Add alpha and beta"));

        // 3. Regex pickaxe (-G)
        let pickaxe_g = rt
            .block_on(toolbox.call(
                "git_log",
                json!({
                    "range": "HEAD",
                    "pickaxe": "return [0-9]{2};",
                    "pickaxe_regex": true,
                    "oneline": true
                }),
            ))
            .unwrap();
        assert!(
            pickaxe_g
                .as_str()
                .unwrap()
                .contains("Update beta return value")
        );

        // 4. Line evolution (-L start,end:path) and redundant matching paths tolerance
        let line_hist = rt
            .block_on(toolbox.call(
                "git_log",
                json!({
                    "range": "HEAD",
                    "paths": ["alpha.c"],
                    "line_range": { "path": "alpha.c", "start_line": 1, "end_line": 6 }
                }),
            ))
            .unwrap();
        let line_hist_text = line_hist.as_str().unwrap();
        assert!(line_hist_text.contains("Handle negative input in compute_val"));
        assert!(line_hist_text.contains("-    return x + 1;"));

        // 5. Symbol evolution (-L :symbol:path) on C top-level function
        let sym_hist = rt
            .block_on(toolbox.call(
                "git_log",
                json!({
                    "range": "HEAD",
                    "line_range": { "path": "alpha.c", "symbol": "compute_val" }
                }),
            ))
            .unwrap();
        assert!(
            sym_hist
                .as_str()
                .unwrap()
                .contains("Handle negative input in compute_val")
        );

        // 6. Conflicting paths alongside line_range and unsafe symbol injection are rejected
        assert!(
            rt.block_on(toolbox.call(
                "git_log",
                json!({
                    "range": "HEAD",
                    "paths": ["beta.c"],
                    "line_range": { "path": "alpha.c", "start_line": 1, "end_line": 2 }
                }),
            ))
            .is_err()
        );
        assert!(
            rt.block_on(toolbox.call(
                "git_log",
                json!({
                    "range": "HEAD",
                    "line_range": { "path": "alpha.c", "symbol": "bad:inject" }
                }),
            ))
            .is_err()
        );

        // 7. normalize_args canonicalizes omitted vs explicit default parameters to one cache key
        let count_before = toolbox.cache.read().unwrap().len();
        let _ = rt
            .block_on(toolbox.call("git_log", json!({ "range": "HEAD" })))
            .unwrap();
        let count_after_first = toolbox.cache.read().unwrap().len();
        assert_eq!(count_after_first, count_before + 1);
        let _ = rt
            .block_on(toolbox.call(
                "git_log",
                json!({
                    "range": "HEAD",
                    "limit": 10,
                    "paths": [],
                    "pickaxe": "",
                    "pickaxe_regex": false,
                    "oneline": false
                }),
            ))
            .unwrap();
        assert_eq!(toolbox.cache.read().unwrap().len(), count_after_first);
    }

    #[test]
    fn test_tool_declarations_come_in_a_stable_order() {
        // The declarations go into every request, so their order is part of
        // the response cache key and of the prompt prefix a provider can
        // cache. They must not depend on the registry's hash map order,
        // which is random for every new registry.
        let repo = get_test_paths();
        let names = |tb: &ToolBox| -> Vec<String> {
            tb.get_declarations_generic()
                .into_iter()
                .map(|t| t.name)
                .collect()
        };
        let first = names(&ToolBox::new(repo.clone()));
        let mut sorted = first.clone();
        sorted.sort();
        assert_eq!(first, sorted, "declarations are not in name order");
        assert_eq!(first, names(&ToolBox::new(repo)));
    }

    /// Builds a reference repo whose content cannot be confused with the review
    /// repo's, so a test can tell which one actually answered.
    ///
    /// The pin, `v6.12`, is deliberately not the tip: one more commit lands on
    /// top of it, as on a tracking clone, so a read that ignores the pin and
    /// serves the tip is visible as `ndo_tip_only`.
    fn setup_reference_repo() -> (tempfile::TempDir, PathBuf) {
        let temp_dir = tempfile::tempdir().unwrap();
        let repo_path = temp_dir.path().to_path_buf();

        let run_git = |args: &[&str]| {
            let status = crate::git_cmd::in_dir(&repo_path)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success());
        };

        run_git(&["init"]);
        run_git(&["config", "user.name", "Test User"]);
        run_git(&["config", "user.email", "test@example.com"]);
        std::fs::create_dir_all(repo_path.join("include/linux")).unwrap();
        std::fs::write(
            repo_path.join("include/linux/netdevice.h"),
            "struct net_device_ops {\n\tint (*ndo_open)(struct net_device *dev);\n};\n",
        )
        .unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-m", "Reference kernel tree"]);
        run_git(&["tag", "v6.12"]);
        std::fs::write(
            repo_path.join("include/linux/netdevice.h"),
            "struct net_device_ops {\n\tint (*ndo_open)(struct net_device *dev);\n\
             \tint (*ndo_tip_only)(struct net_device *dev);\n};\n",
        )
        .unwrap();
        run_git(&["commit", "-am", "Past the pin"]);

        (temp_dir, repo_path)
    }

    /// Builds a second reference repo, a stand-in for rdma-core, whose content
    /// cannot be confused with either the review repo or the kernel fixture.
    ///
    /// Its pin, `v59`, is not the tip either: a commit past it adds
    /// `rdma_tip_only`. It also carries a `v6.12` tag, deliberately on a
    /// different commit than the kernel fixture's, so a cache keyed on the tag
    /// name alone would serve one tree's answer for the other.
    fn setup_rdma_reference_repo() -> (tempfile::TempDir, PathBuf) {
        let temp_dir = tempfile::tempdir().unwrap();
        let repo_path = temp_dir.path().to_path_buf();

        let run_git = |args: &[&str]| {
            let status = crate::git_cmd::in_dir(&repo_path)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success());
        };

        run_git(&["init"]);
        run_git(&["config", "user.name", "Test User"]);
        run_git(&["config", "user.email", "test@example.com"]);
        std::fs::create_dir_all(repo_path.join("providers/ionic")).unwrap();
        let abi = repo_path.join("providers/ionic/ionic-abi.h");
        std::fs::write(&abi, "struct ionic_ctx_resp {\n\t__u32 version;\n};\n").unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-m", "Reference rdma-core tree"]);
        run_git(&["tag", "v6.12"]);
        std::fs::write(
            &abi,
            "struct ionic_ctx_resp {\n\t__u32 version;\n\t__u32 udma_count;\n};\n",
        )
        .unwrap();
        run_git(&["commit", "-am", "rdma-core release"]);
        run_git(&["tag", "v59"]);
        std::fs::write(
            &abi,
            "struct ionic_ctx_resp {\n\t__u32 version;\n\t__u32 udma_count;\n\
             \t__u32 rdma_tip_only;\n};\n",
        )
        .unwrap();
        run_git(&["commit", "-am", "rdma past the pin"]);

        (temp_dir, repo_path)
    }

    /// A reference named `name` pinned at `tag`, with the commit it resolves to
    /// filled in as startup validation would.
    fn pinned_named(
        name: &str,
        kind: crate::settings::ReferenceKind,
        path: PathBuf,
        tag: &str,
    ) -> crate::toolbox::ReferenceRepo {
        let commit = rev_parse(&path, &format!("{tag}^{{commit}}"));
        crate::toolbox::ReferenceRepo {
            name: name.to_string(),
            kind,
            path,
            revision: tag.to_string(),
            commit,
            description: (kind == crate::settings::ReferenceKind::Source)
                .then(|| "A userspace tree.".to_string()),
            applies_to: None,
        }
    }

    /// The kernel fixture as the "kernel" reference, pinned at `v6.12`.
    fn pinned_reference(path: PathBuf) -> crate::toolbox::ReferenceRepo {
        pinned_named(
            "kernel",
            crate::settings::ReferenceKind::Kernel,
            path,
            "v6.12",
        )
    }

    /// The rdma-core fixture as the "rdma-core" reference, pinned at `v59`.
    fn pinned_rdma(path: PathBuf) -> crate::toolbox::ReferenceRepo {
        pinned_named(
            "rdma-core",
            crate::settings::ReferenceKind::Source,
            path,
            "v59",
        )
    }

    /// A reference that is never read, for tests that only inspect schemas.
    fn unread_named(
        name: &str,
        kind: crate::settings::ReferenceKind,
        revision: &str,
    ) -> crate::toolbox::ReferenceRepo {
        crate::toolbox::ReferenceRepo {
            name: name.to_string(),
            kind,
            path: PathBuf::from("/nonexistent"),
            revision: revision.to_string(),
            commit: "0".repeat(40),
            description: None,
            applies_to: None,
        }
    }

    /// A kernel reference that is never read.
    fn unread_reference(revision: &str) -> crate::toolbox::ReferenceRepo {
        unread_named("kernel", crate::settings::ReferenceKind::Kernel, revision)
    }

    fn rev_parse(repo: &std::path::Path, rev: &str) -> String {
        let output = crate::git_cmd::in_dir(repo)
            .args(["rev-parse", rev])
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    /// The whole point: a `repo: "kernel"` read must reach the reference tree,
    /// not the repository under review.
    #[test]
    fn reference_reads_hit_the_reference_repo() {
        let (_review_dir, review_path) = setup_test_repo();
        let (_ref_dir, ref_path) = setup_reference_repo();
        let toolbox = ToolBox::new(review_path).with_reference(pinned_reference(ref_path));
        let rt = Runtime::new().unwrap();

        let args = json!({
            "repo": "kernel",
            "revision": "v6.12",
            "pattern": "net_device_ops",
            "is_literal": true,
        });
        let result = rt.block_on(toolbox.call("git_grep", args)).unwrap();
        assert!(
            result_text(&result).contains("netdevice.h"),
            "expected a hit in the reference tree: {result:?}"
        );

        // The review repo has no such file, so the same search there must come
        // back empty rather than quietly reusing the reference answer.
        let args = json!({
            "revision": "HEAD",
            "pattern": "net_device_ops",
            "is_literal": true,
        });
        let result = rt.block_on(toolbox.call("git_grep", args)).unwrap();
        let content = result_text(&result);
        assert!(
            !content.contains("netdevice.h"),
            "the review repo must not answer with reference content: {result:?}"
        );
    }

    /// Asking for a repository that was never configured has to say so. Falling
    /// back to the review repo would answer a question about the kernel with a
    /// search of the driver, and "no matches" reads as a fact.
    #[test]
    fn reference_read_without_a_reference_configured_is_an_error() {
        let (_review_dir, review_path) = setup_test_repo();
        let toolbox = ToolBox::new(review_path);
        let rt = Runtime::new().unwrap();

        let args = json!({ "repo": "kernel", "revision": "HEAD", "pattern": "anything" });
        let err = rt
            .block_on(toolbox.call("git_grep", args))
            .expect_err("must not silently search the review repo");
        let msg = err.to_string();
        assert!(
            msg.contains("git.references"),
            "the error must name the missing setting: {msg}"
        );
    }

    /// The virtual head is a commit in the review worktree. Rewriting `HEAD`
    /// into it before querying the kernel tree would ask for an object that is
    /// not there, and this is the failure most likely to survive review.
    #[test]
    fn virtual_head_does_not_leak_into_reference_reads() {
        let (_review_dir, review_path) = setup_test_repo();
        let (_ref_dir, ref_path) = setup_reference_repo();

        let review_head = rev_parse(&review_path, "HEAD~1");
        let pin = rev_parse(&ref_path, "v6.12^{commit}");

        let mut toolbox = ToolBox::new(review_path).with_reference(pinned_reference(ref_path));
        toolbox.set_virtual_head(review_head.clone());

        // Same input, two repositories, two correct answers.
        let args = json!({ "revision": "HEAD", "pattern": "x" });
        assert_eq!(
            toolbox.context.resolve_ref(&args, "HEAD").unwrap(),
            review_head,
            "the review repo still gets the virtual head"
        );

        let args = json!({ "repo": "kernel", "revision": "HEAD", "pattern": "x" });
        assert_eq!(
            toolbox.context.resolve_ref(&args, "HEAD").unwrap(),
            pin,
            "the reference repo gets its pinned commit, never the virtual head"
        );

        // HEAD inside a larger expression is the pin too. These are the forms
        // the model actually sends -- git_show's own schema example is
        // `HEAD:README.md` -- and each would otherwise read the clone's tip.
        assert_eq!(
            toolbox
                .context
                .resolve_ref(&args, "HEAD:include/linux/netdevice.h")
                .unwrap(),
            format!("{pin}:include/linux/netdevice.h")
        );
        assert_eq!(
            toolbox.context.resolve_ref(&args, "HEAD~1..HEAD").unwrap(),
            format!("{pin}~1..{pin}")
        );
        assert_eq!(toolbox.context.resolve_ref(&args, "").unwrap(), pin);

        // Git's `@` shorthand for HEAD is the pin as well, in every position
        // HEAD is; left alone it would read the clone's tip.
        for (raw, want) in [
            ("@", pin.clone()),
            ("@~1", format!("{pin}~1")),
            ("@^", format!("{pin}^")),
            (
                "@:include/linux/netdevice.h",
                format!("{pin}:include/linux/netdevice.h"),
            ),
            ("v6.11..@", format!("v6.11..{pin}")),
            ("@..@", format!("{pin}..{pin}")),
        ] {
            assert_eq!(
                toolbox.context.resolve_ref(&args, raw).unwrap(),
                want,
                "{raw}"
            );
        }
        // `@{...}` names a reflog entry or an upstream, not HEAD itself, and
        // an `@` inside a ref name is just a character.
        for raw in ["@{upstream}", "@{-1}", "user@host", "v6.12:dir/@"] {
            assert_eq!(toolbox.context.resolve_ref(&args, raw).unwrap(), raw);
        }
        // A ref that merely ends in HEAD names something else and is left be.
        assert_eq!(
            toolbox.context.resolve_ref(&args, "origin/HEAD").unwrap(),
            "origin/HEAD"
        );

        // An explicit revision is still honoured, so the model can ask whether
        // something changed in a later release.
        assert_eq!(
            toolbox.context.resolve_ref(&args, "v6.13").unwrap(),
            "v6.13"
        );
    }

    /// git_show keeps its own cache keyed on the object name. A tag names a
    /// different commit in each repository, so the key must separate them or one
    /// repo is served the other's content with no symptom.
    #[test]
    fn git_show_cache_does_not_collide_across_repos() {
        let (_review_dir, review_path) = setup_test_repo();
        let (_ref_dir, ref_path) = setup_reference_repo();

        // Same tag name in both repositories, pointing at different commits.
        let status = crate::git_cmd::in_dir(&review_path)
            .args(["tag", "v6.12"])
            .status()
            .unwrap();
        assert!(status.success());

        let toolbox = ToolBox::new(review_path).with_reference(pinned_reference(ref_path));
        let rt = Runtime::new().unwrap();

        let review = rt
            .block_on(toolbox.call("git_show", json!({ "object": "v6.12" })))
            .unwrap();
        let reference = rt
            .block_on(toolbox.call("git_show", json!({ "repo": "kernel", "object": "v6.12" })))
            .unwrap();

        let review = result_text(&review);
        let reference = result_text(&reference);
        assert!(review.contains("Second commit"), "{review}");
        assert!(reference.contains("Reference kernel tree"), "{reference}");
        assert_ne!(review, reference);
    }

    /// With nothing to point at, the model must not be offered the option: every
    /// attempt would cost a turn to learn what the schema could have said.
    #[test]
    fn repo_argument_is_hidden_when_no_reference_is_configured() {
        let (_review_dir, review_path) = setup_test_repo();

        let bare = ToolBox::new(review_path.clone());
        for tool in bare.get_declarations_generic() {
            assert!(
                tool.parameters["properties"].get("repo").is_none(),
                "{} must not advertise repo without a reference repository",
                tool.name
            );
        }

        let with_ref = ToolBox::new(review_path).with_reference(unread_reference("HEAD"));
        let grep = with_ref
            .get_declarations_generic()
            .into_iter()
            .find(|t| t.name == "git_grep")
            .expect("git_grep is registered");
        assert!(
            grep.parameters["properties"]["repo"]["enum"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "kernel")
        );
    }

    /// The model is deciding what revision to pass while reading this schema,
    /// so what HEAD means belongs here, and the pins belong in the repo
    /// argument beside it.
    ///
    /// Told the revision only elsewhere in the prompt, it sent "HEAD" on about
    /// half its kernel reads. Those were served the pin regardless, but the log
    /// then recorded "HEAD" against a tracking clone whose tip was several
    /// hundred commits off the pinned tag -- indistinguishable from a review
    /// that really had read the wrong tree. git_show, git_log and git_diff name
    /// their revision in `object`, `range` and a base/target pair, so those
    /// arguments carry the note as well. With several references, each pin is
    /// named once, in the repo argument, rather than in every revision
    /// argument of every tool.
    #[test]
    fn the_revision_schema_names_the_pin_when_one_is_configured() {
        let (_review_dir, review_path) = setup_test_repo();

        let pinned = ToolBox::new(review_path.clone()).with_reference(unread_reference("v6.12"));
        let declarations = pinned.get_declarations_generic();
        for tool in &declarations {
            for key in [
                "revision",
                "object",
                "range",
                "base_revision",
                "target_revision",
            ] {
                let Some(arg) = tool.parameters["properties"].get(key) else {
                    continue;
                };
                let desc = arg["description"].as_str().unwrap_or_default();
                assert!(
                    desc.contains("reads that repo's pin"),
                    "{}.{key} must say what HEAD means where the model chooses one: {desc}",
                    tool.name
                );
            }
            if let Some(repo) = tool.parameters["properties"].get("repo") {
                let desc = repo["description"].as_str().unwrap_or_default();
                assert!(
                    desc.contains("kernel (kernel tree, v6.12)"),
                    "{}.repo must name the pin: {desc}",
                    tool.name
                );
            }
        }
        for (tool, key) in [
            ("git_show", "object"),
            ("git_log", "range"),
            ("git_diff", "base_revision"),
            ("git_diff", "target_revision"),
        ] {
            let decl = declarations
                .iter()
                .find(|t| t.name == tool)
                .unwrap_or_else(|| panic!("{tool} is registered"));
            assert!(
                decl.parameters["properties"][key]["description"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("reads that repo's pin"),
                "{tool}.{key} must carry the pin note"
            );
        }

        // Without a reference repository there is no pin to name, and a
        // description inventing one would be worse than silence.
        let bare = ToolBox::new(review_path);
        let grep = bare
            .get_declarations_generic()
            .into_iter()
            .find(|t| t.name == "git_grep")
            .expect("git_grep is registered");
        assert!(
            !grep.parameters["properties"]["revision"]["description"]
                .as_str()
                .unwrap_or_default()
                .contains("pin"),
            "a single-repository review has nothing to pin"
        );
    }

    /// A reference read reports the revision it was served, not the one asked
    /// for.
    ///
    /// The two differ whenever the caller leaves the revision unpinned, which
    /// is most of the time. Recording only the request makes a correct review
    /// and one reading a stale tracking clone produce identical logs.
    #[test]
    fn a_reference_read_reports_the_revision_it_was_served() {
        let (_review_dir, review_path) = setup_test_repo();
        let (_ref_dir, ref_path) = setup_reference_repo();
        let pin_sha = rev_parse(&ref_path, "v6.12^{commit}");
        let tip_sha = rev_parse(&ref_path, "HEAD");
        let toolbox = ToolBox::new(review_path).with_reference(pinned_reference(ref_path));
        let rt = Runtime::new().unwrap();

        // Asked for HEAD, served the pin: the case the log could not show.
        let res = rt
            .block_on(toolbox.call(
                "git_grep",
                json!({
                    "repo": "kernel", "revision": "HEAD",
                    "pattern": "net_device_ops", "is_literal": true
                }),
            ))
            .expect("the reference read must succeed");
        assert_eq!(
            served_revision(&res).as_deref(),
            Some(pin_sha.as_str()),
            "an unpinned reference read must say which commit it was served: {res}"
        );
        assert_eq!(
            served_repo(&res).as_deref(),
            Some("kernel"),
            "a reference read must say which reference it read: {res}"
        );

        // An explicitly named revision is honoured, so the annotation has to
        // follow the call rather than repeat the configuration.
        let res = rt
            .block_on(toolbox.call(
                "git_grep",
                json!({
                    "repo": "kernel", "revision": tip_sha,
                    "pattern": "net_device_ops", "is_literal": true
                }),
            ))
            .expect("the reference read must succeed");
        assert_eq!(
            served_revision(&res).as_deref(),
            Some(tip_sha.as_str()),
            "a named revision must be reported as read, not replaced by the pin: {res}"
        );

        // git_show names its revision inside `object`. `HEAD:path` is the form
        // its own schema example teaches, and it must be served -- and
        // reported as -- the pin, not the clone's tip.
        let res = rt
            .block_on(toolbox.call(
                "git_show",
                json!({ "repo": "kernel", "object": "HEAD:include/linux/netdevice.h" }),
            ))
            .expect("the reference read must succeed");
        let content = result_text(&res);
        assert!(content.contains("ndo_open"), "{content}");
        assert!(
            !content.contains("ndo_tip_only"),
            "HEAD in the kernel tree must read the pin, not the tip: {content}"
        );
        assert_eq!(
            served_revision(&res).as_deref(),
            Some(pin_sha.as_str()),
            "{res}"
        );

        // An object naming another revision is read and reported as that
        // revision, never misreported as the pin.
        let object = format!("{tip_sha}:include/linux/netdevice.h");
        let res = rt
            .block_on(toolbox.call("git_show", json!({ "repo": "kernel", "object": object })))
            .expect("the reference read must succeed");
        assert!(result_text(&res).contains("ndo_tip_only"), "{res}");
        assert_eq!(
            served_revision(&res).as_deref(),
            Some(tip_sha.as_str()),
            "{res}"
        );

        // A log range is reported with both ends resolved.
        let res = rt
            .block_on(toolbox.call(
                "git_log",
                json!({ "repo": "kernel", "range": format!("HEAD..{tip_sha}") }),
            ))
            .expect("the reference read must succeed");
        assert_eq!(
            served_revision(&res),
            Some(format!("{pin_sha}..{tip_sha}")),
            "{res}"
        );
        assert!(result_text(&res).contains("Past the pin"), "{res}");

        // A review-repo read is unaffected: its revision means what it says.
        let res = rt
            .block_on(toolbox.call(
                "git_grep",
                json!({"revision": "HEAD", "pattern": "fn", "is_literal": true}),
            ))
            .expect("the review read must succeed");
        assert!(
            served_revision(&res).is_none(),
            "only reference reads are substituted, so only they need the note: {res}"
        );
        assert!(
            served_repo(&res).is_none(),
            "a review read is not a reference read: {res}"
        );
    }

    /// The pin is inserted literally. A `$` in a revision would otherwise be
    /// read as a capture-group reference and quietly change what is served.
    #[test]
    fn head_substitution_inserts_the_replacement_literally() {
        let (_review_dir, review_path) = setup_test_repo();
        let toolbox = ToolBox::new(review_path).with_reference(crate::toolbox::ReferenceRepo {
            commit: "a$1b${2}c".to_string(),
            ..unread_reference("odd")
        });
        let args = json!({ "repo": "kernel" });
        assert_eq!(
            toolbox.context.resolve_ref(&args, "HEAD~1").unwrap(),
            "a$1b${2}c~1"
        );
        assert_eq!(
            toolbox.context.resolve_ref(&args, "@:x").unwrap(),
            "a$1b${2}c:x"
        );
    }

    /// A tool result's text: most tools return it as a plain string, and the
    /// rest carry it under `content`.
    fn result_text(res: &serde_json::Value) -> &str {
        res.as_str()
            .or_else(|| res["content"].as_str())
            .unwrap_or_default()
    }

    /// The reference and commit a plain-text reference read names in its
    /// header line.
    fn read_header(text: &str) -> Option<(String, String)> {
        let header = text.lines().next()?.strip_prefix("[repo ")?;
        let (repo, revision) = header.strip_suffix(']')?.split_once(" @ ")?;
        Some((repo.to_string(), revision.to_string()))
    }

    /// The commit a reference read says it was served: the header line of a
    /// plain-text result, or the field of a JSON one.
    fn served_revision(res: &serde_json::Value) -> Option<String> {
        match res.as_str() {
            Some(text) => read_header(text).map(|(_, revision)| revision),
            None => res[crate::toolbox::REVISION_READ_KEY]
                .as_str()
                .map(str::to_string),
        }
    }

    /// The reference a read says it came from, read the same way.
    fn served_repo(res: &serde_json::Value) -> Option<String> {
        match res.as_str() {
            Some(text) => read_header(text).map(|(repo, _)| repo),
            None => res[crate::toolbox::REPO_READ_KEY]
                .as_str()
                .map(str::to_string),
        }
    }

    /// A registered tool that reads no repository, so declares no `repo`.
    struct NoRepoTool;

    #[async_trait::async_trait]
    impl crate::toolbox::framework::LlmTool<crate::toolbox::SashikoToolContext> for NoRepoTool {
        fn name(&self) -> &'static str {
            "no_repo"
        }
        fn description(&self) -> &'static str {
            "reads no repository"
        }
        fn parameters(&self) -> serde_json::Value {
            json!({ "type": "object", "properties": { "name": { "type": "string" } } })
        }
        async fn call(
            &self,
            _args: serde_json::Value,
            _context: &crate::toolbox::SashikoToolContext,
        ) -> anyhow::Result<serde_json::Value> {
            Ok(json!({ "ok": true }))
        }
    }

    /// Only tools that take `repo` are checked and annotated for it. A stray
    /// `repo` on a tool that reads no repository must neither fail a call that
    /// ran nor earn a revision_read note for a read of the kernel tree that
    /// never happened.
    #[test]
    fn tools_without_a_repo_argument_ignore_it() {
        let (_review_dir, review_path) = setup_test_repo();
        let (_ref_dir, ref_path) = setup_reference_repo();
        let rt = Runtime::new().unwrap();
        let args = json!({ "name": "x", "repo": "kernel" });

        let mut grounded =
            ToolBox::new(review_path.clone()).with_reference(pinned_reference(ref_path));
        grounded.register_tool(NoRepoTool);
        let res = rt
            .block_on(grounded.call("no_repo", args.clone()))
            .expect("a tool without repo must ignore it");
        assert!(
            served_revision(&res).is_none(),
            "no_repo did not read the kernel tree: {res}"
        );
        assert!(
            served_repo(&res).is_none(),
            "read_prompt did not read a reference repository: {res}"
        );

        // Nothing configured, and an unknown value: still ignored.
        let mut bare = ToolBox::new(review_path);
        bare.register_tool(NoRepoTool);
        rt.block_on(bare.call("no_repo", args))
            .expect("repo is not validated for a tool that does not take it");
        rt.block_on(bare.call("no_repo", json!({ "name": "x", "repo": "x" })))
            .expect("repo is not validated for a tool that does not take it");
    }

    /// Two "revisions" that are really paths outside the work tree make git
    /// diff fall back to `--no-index` and compare them as plain files. The
    /// model supplies both, so the tool must refuse them. Identical files are
    /// the telling case: without the fix git exits 0 with an empty diff and
    /// the tool reports success, confirming what a host file contains (and a
    /// pair of differing files past the capture cap comes back verbatim).
    #[test]
    fn git_diff_revisions_cannot_name_host_files() {
        let (_dir, repo_path) = setup_test_repo();
        let outside = tempfile::tempdir().unwrap();
        let a = outside.path().join("a.txt");
        let b = outside.path().join("b.txt");
        std::fs::write(&a, "host secret\n").unwrap();
        std::fs::write(&b, "host secret\n").unwrap();

        let toolbox = ToolBox::new(repo_path);
        let rt = Runtime::new().unwrap();
        let args = json!({
            "base_revision": a.to_str().unwrap(),
            "target_revision": b.to_str().unwrap(),
        });
        match rt.block_on(toolbox.call("git_diff", args)) {
            Err(e) => assert!(
                !e.to_string().contains("host secret"),
                "the refusal must not echo the file: {e}"
            ),
            Ok(res) => panic!("a host path must not be diffed: {res}"),
        }
    }

    /// The suggestion is computed on the name ToolBox normalized, so padding
    /// and case do not hide the near miss. A second call fails the same way,
    /// which shows the error was not cached as if it were a result.
    #[test]
    fn unknown_tool_suggests_the_near_miss_after_normalization() {
        let toolbox = ToolBox::new(PathBuf::from("."));
        let rt = Runtime::new().unwrap();

        for attempt in ["first", "second"] {
            let err = rt
                .block_on(toolbox.call("  GIT_GRAY ", json!({})))
                .expect_err("an unregistered name must not dispatch")
                .to_string();
            assert!(
                err.contains(r#"Tool not found: "git_gray"."#),
                "{attempt} call must quote the normalized name: {err}"
            );
            assert!(
                err.contains(r#"Did you mean "git_grep"?"#),
                "{attempt} call must suggest git_grep: {err}"
            );
        }
        assert!(
            toolbox.cache.read().unwrap().is_empty(),
            "an unknown tool must leave nothing in the cache"
        );
    }

    /// The same refusal holds in every reference repository: pointing the tool
    /// at a reference tree must not reopen the host-file hole.
    #[test]
    fn git_diff_reference_revisions_cannot_name_host_files() {
        let (_review_dir, review_path) = setup_test_repo();
        let (_ref_dir, ref_path) = setup_reference_repo();
        let (_rdma_dir, rdma_path) = setup_rdma_reference_repo();
        let outside = tempfile::tempdir().unwrap();
        let a = outside.path().join("a.txt");
        let b = outside.path().join("b.txt");
        std::fs::write(&a, "host secret\n").unwrap();
        std::fs::write(&b, "host secret\n").unwrap();

        let toolbox = ToolBox::new(review_path)
            .with_reference(pinned_reference(ref_path))
            .with_reference(pinned_rdma(rdma_path));
        let rt = Runtime::new().unwrap();
        for repo in ["kernel", "rdma-core"] {
            let args = json!({
                "repo": repo,
                "base_revision": a.to_str().unwrap(),
                "target_revision": b.to_str().unwrap(),
            });
            match rt.block_on(toolbox.call("git_diff", args)) {
                Err(e) => assert!(
                    !e.to_string().contains("host secret"),
                    "the refusal must not echo the file: {e}"
                ),
                Ok(res) => panic!("a host path must not be diffed in {repo}: {res}"),
            }
        }
    }

    /// Each reference is read in its own root: a search in one never sees the
    /// other's files, and the review repo sees neither.
    #[test]
    fn two_references_route_to_their_own_roots() {
        let (_review_dir, review_path) = setup_test_repo();
        let (_ref_dir, ref_path) = setup_reference_repo();
        let (_rdma_dir, rdma_path) = setup_rdma_reference_repo();
        let toolbox = ToolBox::new(review_path.clone())
            .with_reference(pinned_reference(ref_path.clone()))
            .with_reference(pinned_rdma(rdma_path.clone()));
        let rt = Runtime::new().unwrap();

        let find = |repo: Option<&str>| {
            let mut args = json!({ "revision": "HEAD", "pattern": "struct", "is_literal": true });
            if let Some(repo) = repo {
                args["repo"] = json!(repo);
            }
            let res = rt
                .block_on(toolbox.call("git_grep", args.clone()))
                .unwrap_or_else(|e| panic!("{args}: {e}"));
            result_text(&res).to_string()
        };
        let kernel = find(Some("kernel"));
        assert!(kernel.contains("netdevice.h"), "{kernel}");
        assert!(!kernel.contains("ionic-abi.h"), "{kernel}");
        let rdma = find(Some("rdma-core"));
        assert!(rdma.contains("ionic-abi.h"), "{rdma}");
        assert!(!rdma.contains("netdevice.h"), "{rdma}");
        let review = find(None);
        assert!(!review.contains("netdevice.h"), "{review}");
        assert!(!review.contains("ionic-abi.h"), "{review}");

        let ctx = &toolbox.context;
        assert_eq!(
            ctx.repo_root(&json!({ "repo": "kernel" })).unwrap(),
            ref_path
        );
        assert_eq!(
            ctx.repo_root(&json!({ "repo": "rdma-core" })).unwrap(),
            rdma_path
        );
        assert_eq!(ctx.repo_root(&json!({})).unwrap(), review_path);
    }

    /// HEAD, `@` and an omitted revision mean each reference's own pin, never
    /// another reference's and never the review's virtual head.
    #[test]
    fn head_maps_to_each_references_own_pin() {
        let (_review_dir, review_path) = setup_test_repo();
        let (_ref_dir, ref_path) = setup_reference_repo();
        let (_rdma_dir, rdma_path) = setup_rdma_reference_repo();
        let kernel_pin = rev_parse(&ref_path, "v6.12^{commit}");
        let rdma_pin = rev_parse(&rdma_path, "v59^{commit}");
        let review_head = rev_parse(&review_path, "HEAD~1");

        let mut toolbox = ToolBox::new(review_path)
            .with_reference(pinned_reference(ref_path))
            .with_reference(pinned_rdma(rdma_path));
        toolbox.set_virtual_head(review_head.clone());

        for (repo, pin) in [("kernel", &kernel_pin), ("rdma-core", &rdma_pin)] {
            let args = json!({ "repo": repo });
            let resolve = |raw: &str| toolbox.context.resolve_ref(&args, raw).unwrap();
            assert_eq!(&resolve("HEAD"), pin, "{repo}");
            assert_eq!(&resolve(""), pin, "{repo}");
            assert_eq!(resolve("@:x"), format!("{pin}:x"), "{repo}");
            assert_eq!(resolve("HEAD~1..HEAD"), format!("{pin}~1..{pin}"), "{repo}");
            assert!(!resolve("HEAD").contains(&review_head), "{repo}");
        }

        let rt = Runtime::new().unwrap();
        let res = rt
            .block_on(toolbox.call(
                "git_show",
                json!({ "repo": "rdma-core", "object": "HEAD:providers/ionic/ionic-abi.h" }),
            ))
            .expect("the reference read must succeed");
        let content = result_text(&res);
        assert!(content.contains("udma_count"), "{content}");
        assert!(
            !content.contains("rdma_tip_only"),
            "HEAD in rdma-core must read its pin, not the tip: {content}"
        );
        assert_eq!(served_revision(&res).as_deref(), Some(rdma_pin.as_str()));
        assert_eq!(served_repo(&res).as_deref(), Some("rdma-core"));
    }

    /// The repo enum is "review" and then the references in configured order,
    /// identical in every tool that takes it, and its description names each
    /// reference with its kind and pin.
    #[test]
    fn repo_enum_lists_names_in_config_order() {
        use crate::settings::ReferenceKind;
        let (_review_dir, review_path) = setup_test_repo();
        let toolbox = ToolBox::new(review_path).with_references([
            unread_named("rdma-core", ReferenceKind::Source, "ionic-rdma-v59"),
            unread_reference("v6.18"),
        ]);

        let mut seen = 0;
        for tool in toolbox.get_declarations_generic() {
            let Some(repo) = tool.parameters["properties"].get("repo") else {
                continue;
            };
            seen += 1;
            assert_eq!(
                repo["enum"],
                json!(["review", "rdma-core", "kernel"]),
                "{}",
                tool.name
            );
            let desc = repo["description"].as_str().unwrap();
            for needle in [
                "rdma-core (source, ionic-rdma-v59)",
                "kernel (kernel tree, v6.18)",
            ] {
                assert!(
                    desc.contains(needle),
                    "{}: missing {needle}: {desc}",
                    tool.name
                );
            }
        }
        assert_eq!(seen, 8, "every git tool takes repo");
    }

    /// A configured reference left out of this patch by its `applies_to`.
    fn dormant(name: &str, globs: &[&str]) -> crate::toolbox::DormantReference {
        crate::toolbox::DormantReference {
            name: name.to_string(),
            applies_to: globs.iter().map(|g| g.to_string()).collect(),
        }
    }

    /// A dormant reference is offered nowhere: not in the repo enum, not in
    /// any description, and with nothing attached, not as a repo argument or
    /// a pin note at all.
    #[test]
    fn dormant_references_are_not_offered() {
        let (_review_dir, review_path) = setup_test_repo();
        let toolbox = ToolBox::new(review_path.clone())
            .with_references([unread_reference("v6.18")])
            .with_dormant_references([dormant("rdma-core", &["rdma/drv/**"])]);
        let mut seen = 0;
        for tool in toolbox.get_declarations_generic() {
            let props = tool.parameters["properties"].as_object().unwrap();
            if let Some(repo) = props.get("repo") {
                seen += 1;
                assert_eq!(repo["enum"], json!(["review", "kernel"]), "{}", tool.name);
            }
            for (key, arg) in props {
                let desc = arg["description"].as_str().unwrap_or_default();
                assert!(
                    !desc.contains("rdma-core"),
                    "{}.{key} offers a dormant reference: {desc}",
                    tool.name
                );
            }
        }
        assert_eq!(seen, 8, "every git tool takes repo");

        let toolbox = ToolBox::new(review_path)
            .with_dormant_references([dormant("rdma-core", &["rdma/drv/**"])]);
        for tool in toolbox.get_declarations_generic() {
            let props = tool.parameters["properties"].as_object().unwrap();
            assert!(
                !props.contains_key("repo"),
                "{} offers repo with every reference dormant",
                tool.name
            );
            for (key, arg) in props {
                let desc = arg["description"].as_str().unwrap_or_default();
                assert!(
                    !desc.contains("reads that repo's pin") && !desc.contains("rdma-core"),
                    "{}.{key} describes a reference that is not attached: {desc}",
                    tool.name
                );
            }
        }
    }

    /// Every call that names an attached reference counts against it --
    /// cache hits and calls git refuses included -- and nothing else does.
    #[test]
    fn reference_reads_are_counted_per_reference() {
        let (_review_dir, review_path) = setup_test_repo();
        let (_kernel_dir, kernel_path) = setup_reference_repo();
        let (_rdma_dir, rdma_path) = setup_rdma_reference_repo();
        let mut toolbox = ToolBox::new(review_path)
            .with_references([pinned_reference(kernel_path), pinned_rdma(rdma_path)])
            .with_dormant_references([dormant("iproute2", &["ip/**"])]);
        toolbox.register_tool(NoRepoTool);
        assert_eq!(toolbox.reference_reads(), [0, 0]);

        let rt = Runtime::new().unwrap();
        let call = |name: &str, args: serde_json::Value| rt.block_on(toolbox.call(name, args));
        let kernel_grep = json!({ "repo": "kernel", "revision": "HEAD", "pattern": "ndo_open" });

        call("git_grep", kernel_grep.clone()).unwrap();
        let first = toolbox.cache.read().unwrap().len();
        call("git_grep", kernel_grep).unwrap();
        assert_eq!(
            toolbox.cache.read().unwrap().len(),
            first,
            "the second grep must be a cache hit"
        );
        call(
            "git_grep",
            json!({ "repo": "rdma-core", "revision": "HEAD", "pattern": "ionic_ctx_resp" }),
        )
        .unwrap();
        call("git_grep", json!({ "revision": "HEAD", "pattern": "x" })).unwrap();
        call(
            "git_grep",
            json!({ "repo": "iproute2", "revision": "HEAD", "pattern": "x" }),
        )
        .unwrap_err();
        call(
            "git_grep",
            json!({ "repo": "nosuch", "revision": "HEAD", "pattern": "x" }),
        )
        .unwrap_err();
        // A tool that reads no repository is not counted, stray repo or not.
        call("no_repo", json!({ "name": "x", "repo": "kernel" })).unwrap();
        let refused = call(
            "git_grep",
            json!({ "repo": "kernel", "revision": "no-such-tag", "pattern": "x" }),
        )
        .unwrap();
        assert!(
            result_text(&refused).contains("git grep failed"),
            "{refused}"
        );

        assert_eq!(toolbox.reference_reads(), [3, 1]);
    }

    /// Whether a toolbox error is the refusal of a repo name, as opposed to
    /// an unknown tool or a git failure. Matched on the three messages
    /// repo_target writes.
    fn is_repo_refusal(err: &anyhow::Error) -> bool {
        let text = err.to_string();
        [
            "Unknown repo",
            "configured but not attached",
            "No reference repositories are attached",
        ]
        .iter()
        .any(|needle| text.contains(needle))
    }

    /// call_target judges a recorded call without a toolbox, so the counts
    /// shown for a review are only right if it reaches the toolbox's own
    /// answer. Each call goes through both: the per-reference tallies must
    /// equal the toolbox's reads, and a call is Unattached exactly when the
    /// toolbox refused its repo.
    #[test]
    fn call_target_agrees_with_the_toolbox() {
        use crate::toolbox::{CallTarget, call_target};
        let (_review_dir, review_path) = setup_test_repo();
        let (_kernel_dir, kernel_path) = setup_reference_repo();
        let (_rdma_dir, rdma_path) = setup_rdma_reference_repo();
        let toolbox = ToolBox::new(review_path)
            .with_references([pinned_reference(kernel_path), pinned_rdma(rdma_path)])
            .with_dormant_references([dormant("iproute2", &["ip/**"])]);
        let attached: Vec<String> = toolbox
            .references()
            .iter()
            .map(|r| r.name.clone())
            .collect();
        let attached: Vec<&str> = attached.iter().map(String::as_str).collect();
        assert_eq!(attached, ["kernel", "rdma-core"]);

        let grep = |repo: Option<serde_json::Value>| {
            let mut args = json!({ "revision": "HEAD", "pattern": "x" });
            if let Some(repo) = repo {
                args["repo"] = repo;
            }
            ("git_grep", args)
        };
        let calls = [
            grep(None),
            grep(Some(json!("review"))),
            grep(Some(json!("kernel"))),
            // The same call again, served from the cache.
            grep(Some(json!("kernel"))),
            grep(Some(json!("rdma-core"))),
            grep(Some(json!("iproute2"))),
            grep(Some(json!("nope"))),
            grep(Some(json!(""))),
            grep(Some(json!(5))),
            // A tool the review no longer offers, and one it never did.
            ("read_prompt", json!({ "name": "a.md", "repo": "kernel" })),
            ("git_frobnicate", json!({ "repo": "kernel" })),
            (
                "GIT_GREP",
                json!({ "repo": "kernel", "revision": "HEAD", "pattern": "y" }),
            ),
        ];

        let rt = Runtime::new().unwrap();
        let mut tallies = vec![0u64; attached.len()];
        for (tool, args) in calls {
            let outcome = rt.block_on(toolbox.call(tool, args.clone()));
            let target = call_target(tool, args["repo"].as_str(), &attached);
            let refused = outcome.as_ref().is_err_and(is_repo_refusal);
            assert_eq!(
                target == CallTarget::Unattached,
                refused,
                "{tool} {args}: classified {target:?}, toolbox gave {outcome:?}"
            );
            if let CallTarget::Reference(index) = target {
                tallies[index] += 1;
            }
        }
        assert_eq!(tallies, [3, 1]);
        assert_eq!(toolbox.reference_reads(), tallies);
    }

    /// With nothing attached, every name is one the review does not have,
    /// and the toolbox refuses it; a tool that reads no repository, here one
    /// the review does not offer, still ignores the argument.
    #[test]
    fn call_target_with_nothing_attached() {
        use crate::toolbox::{CallTarget, call_target};
        for name in ["kernel", "rdma-core", "nope", ""] {
            assert_eq!(
                call_target("git_grep", Some(name), &[]),
                CallTarget::Unattached,
                "{name:?}"
            );
            assert_eq!(
                call_target("read_prompt", Some(name), &[]),
                CallTarget::NoRepository,
                "{name:?}"
            );
        }
        assert_eq!(call_target("git_grep", None, &[]), CallTarget::Review);
        assert_eq!(
            call_target("git_grep", Some("review"), &[]),
            CallTarget::Review
        );

        let toolbox = ToolBox::new(PathBuf::from("."));
        let rt = Runtime::new().unwrap();
        let err = rt
            .block_on(toolbox.call(
                "git_grep",
                json!({ "repo": "kernel", "revision": "HEAD", "pattern": "x" }),
            ))
            .expect_err("nothing is attached, so no name can be served");
        assert!(is_repo_refusal(&err), "{err}");
    }

    /// tool_reads_repo is derived from the registered schemas, so it must
    /// say yes exactly for the tools that declare repo, under any case or
    /// padding the model uses.
    #[test]
    fn tool_reads_repo_matches_every_declaration() {
        use crate::toolbox::tool_reads_repo;
        let declarations = crate::toolbox::review_registry().declarations();
        let mut reading = Vec::new();
        for decl in &declarations {
            let name = decl["name"].as_str().unwrap();
            let declares = decl["parameters"]["properties"].get("repo").is_some();
            assert_eq!(tool_reads_repo(name), declares, "{name}");
            if declares {
                reading.push(name);
            }
        }
        assert_eq!(
            reading,
            [
                "git_blame",
                "git_diff",
                "git_find_files",
                "git_grep",
                "git_log",
                "git_ls",
                "git_read_files",
                "git_show",
            ]
        );
        assert!(!tool_reads_repo("read_prompt"));
        assert!(tool_reads_repo("  GIT_GREP "));
        assert!(!tool_reads_repo("git_frobnicate"));
    }

    /// Naming a dormant reference says it exists, why it is not attached, and
    /// what is; a name that is not configured at all is still unknown.
    #[test]
    fn a_dormant_reference_names_why_it_is_not_attached() {
        let (_review_dir, review_path) = setup_test_repo();
        let rt = Runtime::new().unwrap();
        let grep = |toolbox: &ToolBox, repo: &str| {
            rt.block_on(toolbox.call(
                "git_grep",
                json!({ "repo": repo, "revision": "HEAD", "pattern": "x" }),
            ))
            .expect_err("a reference that is not attached must not be served")
            .to_string()
        };

        let toolbox = ToolBox::new(review_path.clone())
            .with_references([unread_reference("v6.18")])
            .with_dormant_references([dormant(
                "rdma-core",
                &["rdma/drv/**", "include/uapi/rdma/**"],
            )]);
        let err = grep(&toolbox, "rdma-core");
        for needle in [
            "\"rdma-core\"",
            "configured but not attached",
            "rdma/drv/**, include/uapi/rdma/**",
            "\"review\"",
            "\"kernel\"",
        ] {
            assert!(err.contains(needle), "missing {needle}: {err}");
        }
        let valid = err.split("Valid values here:").nth(1).unwrap();
        assert!(!valid.contains("rdma-core"), "{err}");

        let err = grep(&toolbox, "iproute2");
        assert!(err.contains("Unknown repo 'iproute2'"), "{err}");
        assert!(!err.contains("configured but not attached"), "{err}");

        let only_dormant = ToolBox::new(review_path)
            .with_dormant_references([dormant("rdma-core", &["rdma/drv/**"])]);
        let err = grep(&only_dormant, "rdma-core");
        assert!(err.contains("configured but not attached"), "{err}");
        let valid = err.split("Valid values here:").nth(1).unwrap();
        assert_eq!(valid.trim(), "\"review\" (the code under review).", "{err}");
    }

    /// An unknown name is refused with every valid one, so the retry can be
    /// right.
    #[test]
    fn unknown_repo_lists_valid_names() {
        let (_review_dir, review_path) = setup_test_repo();
        let toolbox = ToolBox::new(review_path).with_references([
            unread_reference("v6.18"),
            unread_named(
                "rdma-core",
                crate::settings::ReferenceKind::Source,
                "ionic-rdma-v59",
            ),
        ]);
        let rt = Runtime::new().unwrap();
        let err = rt
            .block_on(toolbox.call(
                "git_grep",
                json!({ "repo": "iproute2", "revision": "HEAD", "pattern": "x" }),
            ))
            .expect_err("an unknown repo must not be served")
            .to_string();
        for needle in ["iproute2", "\"review\"", "\"kernel\"", "\"rdma-core\""] {
            assert!(err.contains(needle), "missing {needle}: {err}");
        }
    }

    /// The same tag in two references, and in the review repo, names three
    /// different commits. Neither the central cache nor git_show's raw cache
    /// may serve one for another, on the first call or on a repeat.
    #[test]
    fn same_tag_in_two_references_does_not_collide() {
        let (_review_dir, review_path) = setup_test_repo();
        let (_ref_dir, ref_path) = setup_reference_repo();
        let (_rdma_dir, rdma_path) = setup_rdma_reference_repo();
        let status = crate::git_cmd::in_dir(&review_path)
            .args(["tag", "v6.12"])
            .status()
            .unwrap();
        assert!(status.success());

        let toolbox = ToolBox::new(review_path)
            .with_reference(pinned_reference(ref_path))
            .with_reference(pinned_rdma(rdma_path));
        let rt = Runtime::new().unwrap();

        // The second round repeats the first call exactly, which is a central
        // cache hit, and then asks for a line range, which misses the central
        // cache but reads git_show's raw cache under the same object.
        for extra in [
            json!({}),
            json!({}),
            json!({ "start_line": 1, "end_line": 200 }),
        ] {
            let show = |repo: Option<&str>| {
                let mut args = json!({ "object": "v6.12" });
                if let Some(repo) = repo {
                    args["repo"] = json!(repo);
                }
                for (k, v) in extra.as_object().unwrap() {
                    args[k] = v.clone();
                }
                rt.block_on(toolbox.call("git_show", args)).unwrap()
            };
            let kernel = show(Some("kernel"));
            let rdma = show(Some("rdma-core"));
            let review = show(None);

            let text = |v: &serde_json::Value| result_text(v).to_string();
            assert!(text(&kernel).contains("Reference kernel tree"), "{kernel}");
            assert!(!text(&kernel).contains("rdma-core"), "{kernel}");
            assert!(text(&rdma).contains("Reference rdma-core tree"), "{rdma}");
            assert!(!text(&rdma).contains("kernel tree"), "{rdma}");
            assert!(text(&review).contains("Second commit"), "{review}");

            assert_eq!(served_repo(&kernel).as_deref(), Some("kernel"));
            assert_eq!(served_repo(&rdma).as_deref(), Some("rdma-core"));
            assert!(served_repo(&review).is_none());
        }
    }

    /// One clone may back two references at different pins. Each is served its
    /// own pin, so two releases of one tree can be compared.
    #[test]
    fn same_path_two_pins_is_served_per_pin() {
        use crate::settings::ReferenceKind;
        let (_review_dir, review_path) = setup_test_repo();
        let (_ref_dir, ref_path) = setup_reference_repo();
        let tip = rev_parse(&ref_path, "HEAD");
        let toolbox = ToolBox::new(review_path)
            .with_reference(pinned_reference(ref_path.clone()))
            .with_reference(pinned_named(
                "net-next",
                ReferenceKind::Source,
                ref_path,
                &tip,
            ));
        let rt = Runtime::new().unwrap();

        let read = |repo: &str| {
            rt.block_on(toolbox.call(
                "git_show",
                json!({ "repo": repo, "object": "HEAD:include/linux/netdevice.h" }),
            ))
            .unwrap()
        };
        let pinned = read("kernel");
        let next = read("net-next");
        assert!(!result_text(&pinned).contains("ndo_tip_only"), "{pinned}");
        assert!(result_text(&next).contains("ndo_tip_only"), "{next}");
        assert_eq!(served_revision(&next).as_deref(), Some(tip.as_str()));
        assert_eq!(served_repo(&next).as_deref(), Some("net-next"));
    }
}
