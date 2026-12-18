// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Patterns of stored files' paths: matching a path, covering another
//! pattern, and the directory to walk for a pattern's files.

/// Whether `path` matches `pattern`: segments separated by `/`; in a segment,
/// `*` matches any run of characters; a whole segment `**` matches any number
/// of segments, none included.
pub fn pattern_matches(pattern: &str, path: &str) -> bool {
    let pattern: Vec<&str> = pattern.split('/').collect();
    path_matches(&pattern, path)
}

/// [`pattern_matches`], for a pattern already split into its segments.
fn path_matches(pattern: &[&str], path: &str) -> bool {
    let path: Vec<&str> = path.split('/').collect();
    segments_match(pattern, &path, Segments::OfAPath)
}

/// What a pattern's segments are matched against.
#[derive(Clone, Copy, PartialEq)]
enum Segments {
    OfAPath,
    /// Another pattern's, for [`pattern_covers`]: a `**` among them stands
    /// for any number of segments, so only a `**` takes it.
    OfAPattern,
}

/// The one reading of a pattern's segments, for matching a path and for
/// covering another pattern, so the two cannot come to differ on `**`.
fn segments_match(pattern: &[&str], segments: &[&str], of: Segments) -> bool {
    match pattern.split_first() {
        None => segments.is_empty(),
        Some((&"**", rest)) => {
            (0..=segments.len()).any(|skip| segments_match(rest, &segments[skip..], of))
        }
        Some((first, rest)) => segments.split_first().is_some_and(|(segment, others)| {
            !(of == Segments::OfAPattern && *segment == "**")
                && segment_matches(first, segment)
                && segments_match(rest, others, of)
        }),
    }
}

fn segment_matches(pattern: &str, text: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == text,
        Some((head, tail)) => {
            let Some(after) = text.strip_prefix(head) else {
                return false;
            };
            (0..=after.len())
                .filter(|&start| after.is_char_boundary(start))
                .any(|start| segment_matches(tail, &after[start..]))
        }
    }
}

/// Whether every path `narrower` matches, `broader` matches too: so the files
/// found for `broader` hold all of `narrower`'s. `false` where that is not
/// certain, which only costs asking the host for `narrower`; `true` for a
/// pattern that does not cover would lose files, and a save would leave one
/// it should have moved or removed.
///
/// Segment by segment. A `**` of `broader`'s takes any number of
/// `narrower`'s segments, whatever they are. Any other segment of
/// `broader`'s must match `narrower`'s segment read as text, its `*`s
/// included: only a `*` of `broader`'s can take a `*`, and it then takes
/// whatever that `*` would. A `**` of `narrower`'s met by anything but a `**`
/// is not covered: it stands for any number of segments.
pub fn pattern_covers(broader: &str, narrower: &str) -> bool {
    let broader: Vec<&str> = broader.split('/').collect();
    let narrower: Vec<&str> = narrower.split('/').collect();
    segments_match(&broader, &narrower, Segments::OfAPattern)
}

/// The directory a host walks to find a pattern's files: its segments before
/// the first with a `*` (the whole of it but the file name, if none has one).
pub fn pattern_prefix(pattern: &str) -> String {
    let segments: Vec<&str> = pattern.split('/').collect();
    let literal = segments
        .iter()
        .take(segments.len().saturating_sub(1))
        .take_while(|segment| !segment.contains('*'))
        .copied()
        .collect::<Vec<_>>();
    literal.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_match_within_a_segment_and_across_them_with_a_double_star() {
        assert!(pattern_matches(
            "flights/*--0148c34e.json",
            "flights/ycnk-yssy--0148c34e.json"
        ));
        assert!(!pattern_matches(
            "flights/*--0148c34e.json",
            "flights/sub/x--0148c34e.json"
        ));
        assert!(pattern_matches(
            "checks/*--b6c48bd3/**/*.json",
            "checks/m--b6c48bd3/a.json"
        ));
        assert!(pattern_matches(
            "checks/*--b6c48bd3/**/*.json",
            "checks/m--b6c48bd3/2023/a.json"
        ));
        assert!(pattern_matches(
            "logbook/*/*/*-sim-*--*.json",
            "logbook/p/2021/2021-11-03-sim-pa44--1.json"
        ));
        assert!(!pattern_matches(
            "logbook/*/*/*-sim-*--*.json",
            "logbook/p/2021/2021-11-03-vh-abc--1.json"
        ));
        assert_eq!(pattern_prefix("logbook/*/*/*--03993065.json"), "logbook");
        assert_eq!(pattern_prefix("checks/*--b6c48bd3/**/*.json"), "checks");
        assert_eq!(pattern_prefix("pilots/x.json"), "pilots");
    }

    #[test]
    fn a_pattern_covers_one_whose_files_are_all_among_its_own() {
        for (broader, narrower) in [
            ("logbook/*/*/*.json", "logbook/*/*/*--03993065.json"),
            ("logbook/*/*/*.json", "logbook/*--b6c48bd3/*/*.json"),
            ("logbook/*/*/*.json", "logbook/*/*/*.json"),
            ("checks/*/**/*.json", "checks/*--b6c48bd3/**/*.json"),
            ("checks/*/**/*.json", "checks/*/**/*--09090909.json"),
            (
                "checks/*/**/*.json",
                "checks/*--b6c48bd3/**/*--09090909.json",
            ),
            ("flights/*.json", "flights/*--0148c34e.json"),
            ("aircraft/*.json", "aircraft/vh-gkx-duod--01eb5a03.json"),
            (
                "fstd_sessions/**/*.json",
                "fstd_sessions/**/*--f43dbeda.json",
            ),
            ("fstd_sessions/**/*.json", "fstd_sessions/*--f43dbeda.json"),
            (
                "fstd_sessions/**/*.json",
                "fstd_sessions/2026/*--f43dbeda.json",
            ),
            ("checks/*--b6c48bd3/**/*", "checks/*--b6c48bd3/**/*.json"),
            ("**", "logbook/*/*/*.json"),
        ] {
            assert!(
                pattern_covers(broader, narrower),
                "{broader} covers {narrower}"
            );
        }
    }

    #[test]
    fn a_pattern_does_not_cover_one_that_may_match_a_file_it_does_not() {
        for (broader, narrower) in [
            // The narrower of two covers nothing of the broader.
            ("logbook/*--b6c48bd3/*/*.json", "logbook/*/*/*.json"),
            ("flights/*--0148c34e.json", "flights/*.json"),
            // Another kind's directory, another depth, another ending.
            ("logbook/*/*/*.json", "checks/*/*/*.json"),
            ("logbook/*/*/*.json", "logbook/*/*.json"),
            ("logbook/*/*/*.json", "logbook/*/*/*/*.json"),
            ("logbook/*/*/*.json", "logbook/*/*/*"),
            ("logbook/*/*/*.json", "logbook/*/*/*.jsonl"),
            // Any number of directories, where the broader has a fixed number.
            ("logbook/*/*/*.json", "logbook/**/*.json"),
            ("logbook/*/*/*.json", "logbook/*/**/*.json"),
            // `checks/x.json` matches the second and not the first.
            ("checks/*/**/*.json", "checks/**/*.json"),
            (
                "checks/*--b6c48bd3/**/*.json",
                "checks/*--b6c48bd/**/*.json",
            ),
            (
                "checks/*--b6c48bd3/**/*.json",
                "checks/*/**/*--b6c48bd3.json",
            ),
            ("pilots/*.json", "**"),
            ("a/b", "a/b/c"),
            ("a/b/c", "a/b"),
        ] {
            assert!(
                !pattern_covers(broader, narrower),
                "{broader} does not cover {narrower}"
            );
        }
    }

    /// Whatever the rule says is covered is: over these patterns, each
    /// against each, no path matches a covered pattern and not its cover.
    #[test]
    fn no_path_matches_a_covered_pattern_and_not_the_one_covering_it() {
        let patterns = [
            "**",
            "**/*.json",
            "*",
            "*/*",
            "a/**",
            "a/**/*.json",
            "a/*/**/*.json",
            "a/*/*.json",
            "a/*/*/*.json",
            "a/*--b/*/*.json",
            "a/*--b/**/*.json",
            "a/*--b/**/*",
            "a/*/*/*--c.json",
            "a/**/*--c.json",
            "a/*.json",
            "a/*--c.json",
            "a/*c*.json",
            "a/x--c.json",
            "b/*.json",
        ];
        let paths = [
            "a",
            "x.json",
            "a/x.json",
            "a/x--c.json",
            "a/c.json",
            "a/x--c.txt",
            "b/x--c.json",
            "a/p--b/x.json",
            "a/p--b/x--c.json",
            "a/p/x--c.json",
            "a/p--b/2026/x.json",
            "a/p--b/2026/x--c.json",
            "a/p/2026/x--c.json",
            "a/p/2026/x.txt",
            "a/p--b/2026/q/x--c.json",
            "a/p/2026/q/x.json",
        ];
        let mut covered = 0;
        for broader in patterns {
            for narrower in patterns {
                if !pattern_covers(broader, narrower) {
                    continue;
                }
                covered += 1;
                for path in paths {
                    assert!(
                        !pattern_matches(narrower, path) || pattern_matches(broader, path),
                        "{broader} is said to cover {narrower}, but not {path}"
                    );
                }
            }
        }
        // Each covers itself, and some cover others: the rule is not vacuous.
        assert!(covered > patterns.len(), "{covered} pairs covered");
    }
}
