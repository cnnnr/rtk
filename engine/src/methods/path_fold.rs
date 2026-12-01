//! `path-fold` layer: folds the directory prefix a run of path-first lines shares.
//!
//! Many commands print one row per file with the path first (or right after a size column):
//! `cut`/`awk`/`sort` over a file list, `git ls-files`, `find`, `du -a`, `path:line<TAB>...`
//! tables, on Unix (`/`) and Windows (`\\`, `C:\\...`) paths alike. Every row restates the same
//! long directory. A run of at least [`MIN_RUN`] such lines that shares a directory is
//! rewritten as one `[N rows relative to <dir>/]` line followed by exactly N rows with that
//! directory removed, so each original line is `<dir>/` plus the row. The count marks where
//! the folded rows end, so a following line is never mistaken for one of them.
//!
//! Lossless and deterministic; nothing is dropped, so no recall copy is needed. It only
//! fires when the fold costs fewer bytes than it saves, and a line is a path only when its
//! first token (up to the first `:` or TAB, after an optional `<digits><TAB>` size column) looks
//! like a plain relative or absolute path.

use crate::block::Block;
use crate::method::{Method, MethodCtx, MethodInfo, Outcome};

/// Below this a header can never repay itself; above it the byte-cost check in
/// [`fold_prefix`] decides.
const MIN_RUN: usize = 4;

/// Present in every header; also the guard that keeps the method idempotent.
const HEADER_MARK: &str = " rows relative to ";

fn header(rows: usize, prefix: &str) -> String {
    format!("[{rows}{HEADER_MARK}{prefix}]")
}

pub struct PathFold;

impl Method for PathFold {
    fn name(&self) -> &'static str {
        "path-fold"
    }

    fn info(&self) -> MethodInfo {
        MethodInfo::LOSSLESS_TRANSFORM
    }

    fn apply(&self, block: &Block, _ctx: &MethodCtx) -> Outcome {
        let input = block.text;
        // A header already present means this text was folded before: stay idempotent. A CR
        // would be lost by `lines()`, and Windows `\` paths are not handled.
        if input.contains(HEADER_MARK) || input.contains('\r') {
            return Outcome::Continue(input.to_string());
        }

        let lines: Vec<&str> = input.lines().collect();
        let tokens: Vec<Option<(usize, &str)>> = lines.iter().map(|l| path_token(l)).collect();

        let mut out: Vec<String> = Vec::with_capacity(lines.len() + 2);
        let mut changed = false;
        let mut i = 0;
        while i < lines.len() {
            if tokens[i].is_none() {
                out.push(lines[i].to_string());
                i += 1;
                continue;
            }
            let mut end = i;
            while end < lines.len() && tokens[end].is_some() {
                end += 1;
            }
            let run_paths: Vec<&str> = tokens[i..end].iter().flatten().map(|(_, t)| *t).collect();
            match fold_prefix(&run_paths) {
                Some(prefix) => {
                    out.push(header(end - i, prefix));
                    for (line, token) in lines[i..end].iter().zip(&tokens[i..end]) {
                        // The path starts after any size column; cut the prefix out of there.
                        let start = token.map_or(0, |(start, _)| start);
                        out.push(format!(
                            "{}{}",
                            &line[..start],
                            &line[start + prefix.len()..]
                        ));
                    }
                    changed = true;
                }
                None => out.extend(lines[i..end].iter().map(|l| l.to_string())),
            }
            i = end;
        }

        if !changed {
            return Outcome::Continue(input.to_string());
        }
        let mut result = out.join("\n");
        if input.ends_with('\n') {
            result.push('\n');
        }
        Outcome::Continue(result)
    }
}

fn is_separator(c: char) -> bool {
    c == '/' || c == '\\'
}

/// Where a path may start: after a leading `<digits><TAB>` size column (`du -a`), else at 0.
fn path_start(line: &str) -> usize {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 && line.as_bytes().get(digits) == Some(&b'\t') {
        digits + 1
    } else {
        0
    }
}

/// Length of a leading Windows drive (`C:` before a separator), else 0.
fn drive_len(s: &str) -> usize {
    let b = s.as_bytes();
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'/' | b'\\') {
        2
    } else {
        0
    }
}

/// `(start, token)`: the leading path of `line` and where it starts. The token runs to the first
/// `:` or TAB (or the end of the line), not counting the `:` of a `C:` drive, and must plainly be
/// a path: a `/` or `\` separator, a non-empty last component, no empty components (so URLs and
/// UNC paths are out), and only path characters, so prose, diff markers and quoted text never
/// qualify.
fn path_token(line: &str) -> Option<(usize, &str)> {
    let start = path_start(line);
    let rest = &line[start..];
    let drive = drive_len(rest);
    let end = drive
        + rest[drive..]
            .find([':', '\t'])
            .unwrap_or(rest.len() - drive);
    let token = &rest[..end];
    if !token.contains(is_separator) || token.ends_with(is_separator) {
        return None;
    }
    let body = &token[drive..];
    if body
        .chars()
        .zip(body.chars().skip(1))
        .any(|(a, b)| is_separator(a) && is_separator(b))
    {
        return None;
    }
    let first = token.chars().next()?;
    if !(first.is_alphanumeric() || matches!(first, '.' | '/' | '_' | '~')) {
        return None;
    }
    body.chars()
        .all(|c| {
            c.is_alphanumeric()
                || is_separator(c)
                || matches!(c, '.' | '_' | '-' | '+' | '@' | '%' | '=' | ',' | '~')
        })
        .then_some((start, token))
}

/// The directory prefix (with trailing separator) to fold out of a run, or `None` when the run is
/// too short, shares no directory, or folding would not save bytes.
fn fold_prefix<'a>(paths: &[&'a str]) -> Option<&'a str> {
    if paths.len() < MIN_RUN {
        return None;
    }
    let prefix = common_dir_prefix(paths)?;
    if prefix == "./" || prefix == ".\\" {
        return None;
    }
    // Every row saves one prefix; the header line (and its newline) costs more than the prefix.
    let cost = header(paths.len(), prefix).len() + 1;
    (paths.len() * prefix.len() > cost + prefix.len()).then_some(prefix)
}

/// The longest directory prefix every path shares, cut on whole components (`/` or `\`) and
/// including its trailing separator (a slice of the first path). Every path must begin with
/// those exact characters, so a run that mixes `/` and `\` for the same directory is not folded.
/// `None` when nothing but a bare root is shared.
fn common_dir_prefix<'a>(paths: &[&'a str]) -> Option<&'a str> {
    fn dirs(path: &str) -> Vec<&str> {
        match path.rsplit_once(is_separator) {
            Some((dir, _)) => dir.split(is_separator).collect(),
            None => Vec::new(),
        }
    }

    let first_path = *paths.first()?;
    let first = dirs(first_path);
    let mut common = first.len();
    for path in &paths[1..] {
        common = dirs(path)
            .iter()
            .zip(&first)
            .take(common)
            .take_while(|(a, b)| a == b)
            .count();
        if common == 0 {
            return None;
        }
    }
    if common == 0 {
        return None;
    }
    // Components are slices of `first_path`: their lengths plus one separator each.
    let len = first[..common].iter().map(|c| c.len()).sum::<usize>() + common;
    if len <= 1 {
        return None;
    }
    let prefix = first_path.get(..len)?;
    paths
        .iter()
        .all(|p| p.starts_with(prefix))
        .then_some(prefix)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block::ContentFormat;

    fn ctx() -> MethodCtx<'static> {
        MethodCtx { source: "bash" }
    }

    fn apply(input: &str) -> String {
        let block = crate::testutil::block(input, ContentFormat::Term);
        match PathFold.apply(&block, &ctx()) {
            Outcome::Continue(out) | Outcome::ShortCircuit(out) => out,
            Outcome::Skip => input.to_string(),
        }
    }

    /// Reverses the fold: each header's N following rows get its prefix back (after any
    /// leading `<digits><TAB>` size column).
    fn unfold(folded: &str) -> String {
        let mut out = Vec::new();
        let mut lines = folded.lines();
        while let Some(line) = lines.next() {
            let parsed = line
                .strip_prefix('[')
                .and_then(|l| l.strip_suffix(']'))
                .and_then(|l| {
                    let (n, prefix) = l.split_once(HEADER_MARK)?;
                    Some((n.parse::<usize>().ok()?, prefix.to_string()))
                });
            match parsed {
                Some((n, prefix)) => {
                    for _ in 0..n {
                        let row = lines.next().expect("row");
                        let at = path_start(row);
                        out.push(format!("{}{prefix}{}", &row[..at], &row[at..]));
                    }
                }
                None => out.push(line.to_string()),
            }
        }
        out.join("\n") + "\n"
    }

    /// 20 real rows (`path:line<TAB>symbol<TAB>signature`) from a Kotlin symbol listing.
    const TSV: &str = "\
game-client/scene/src/main/kotlin/AmbientEffect.kt:108\tareaEffectsOf\tfun areaEffectsOf(areas: Definitions<AreaDefinition>): Array<IntArray> =
game-client/scene/src/main/kotlin/AreaDetails.kt:156\trowOf\tfun rowOf(
game-client/scene/src/main/kotlin/AreaDetails.kt:197\tdetailsOf\tfun detailsOf(
game-client/scene/src/main/kotlin/AreaDetails.kt:266\tdetailBodyOf\tfun detailBodyOf(parts: List<PackedMesh>): DetailBody {
game-client/scene/src/main/kotlin/AreaGrasses.kt:135\tlayerOf\tfun layerOf(grass: Int): Int = layers[grass]
game-client/scene/src/main/kotlin/AreaGrasses.kt:139\tlayerCountOf\tfun layerCountOf(grass: Int): Int = sets[grass].size
game-client/scene/src/main/kotlin/AreaGrasses.kt:143\tmaterialLayerOf\tfun materialLayerOf(
game-client/scene/src/main/kotlin/AreaGrasses.kt:153\tfollowerOf\tfun followerOf(grass: Int): Int = followers[grass]
game-client/scene/src/main/kotlin/AreaGrasses.kt:161\tmaskReaderOf\tfun maskReaderOf(grass: Int): GrassMasks? = masks[grass]
game-client/scene/src/main/kotlin/AreaGrasses.kt:165\tdensityOf\tfun densityOf(grass: Int): Float =
game-client/scene/src/main/kotlin/AreaWaters.kt:48\twaterOf\tfun waterOf(area: Int): Int = if (area >= 0 && area < ofArea.size) ofArea[area] else ofArea[0]
game-client/scene/src/main/kotlin/AreaWaters.kt:60\twatersOf\tfun watersOf(
game-client/scene/src/main/kotlin/BodyIdentities.kt:20\tidentityOf\tfun identityOf(
game-client/scene/src/main/kotlin/BodyPhysics.kt:56\tweightedBonesOf\tinternal fun weightedBonesOf(part: PackedMesh): WeightedBones {
game-client/scene/src/main/kotlin/CharacterAssembler.kt:81\tlookOf\tprivate fun World.lookOf(
game-client/scene/src/main/kotlin/CharacterAssembler.kt:91\tnpcTypeOf\tprivate fun World.npcTypeOf(entity: Entity): Int? =
game-client/scene/src/main/kotlin/CharacterAssembler.kt:98\twantedOf\tprivate fun World.wantedOf(entity: Entity): Int? {
game-client/scene/src/main/kotlin/CharacterAssembler.kt:124\tequippedTickOf\tprivate fun World.equippedTickOf(entity: Entity): Int =
game-client/scene/src/main/kotlin/ChooseClipsSystem.kt:349\trateOf\tinternal fun rateOf(
game-client/scene/src/main/kotlin/ChooseClipsSystem.kt:382\tactionOf\tinternal fun Predicted.actionOf
";

    #[test]
    fn folds_real_tsv_rows_and_saves_over_20_percent() {
        let out = apply(TSV);
        let mut lines = out.lines();
        assert_eq!(
            lines.next(),
            Some("[20 rows relative to game-client/scene/src/main/kotlin/]")
        );
        assert_eq!(
            lines.next(),
            Some(
                "AmbientEffect.kt:108\tareaEffectsOf\tfun areaEffectsOf(areas: Definitions<AreaDefinition>): Array<IntArray> ="
            )
        );
        let savings = 100.0 - out.len() as f64 / TSV.len() as f64 * 100.0;
        assert!(savings >= 20.0, "expected >=20%, got {savings:.1}%");
    }

    #[test]
    fn fold_is_lossless() {
        assert_eq!(unfold(&apply(TSV)), TSV);
    }

    #[test]
    fn folds_a_bare_path_list() {
        let input: String = (0..10)
            .map(|i| format!("services/billing/src/main/java/com/example/Class{i}.java\n"))
            .collect();
        let out = apply(&input);
        assert!(out.starts_with(
            "[10 rows relative to services/billing/src/main/java/com/example/]\nClass0.java\n"
        ));
        assert_eq!(unfold(&out), input);
    }

    #[test]
    fn folds_only_the_run_and_keeps_surrounding_text() {
        let rows = TSV.to_string();
        let input = format!("277 rows\n{rows}done\n");
        let out = apply(&input);
        assert!(
            out.starts_with("277 rows\n[20 rows relative to game-client/scene/src/main/kotlin/]\n")
        );
        assert!(out.ends_with("Predicted.actionOf\ndone\n"), "{out}");
        assert_eq!(unfold(&out), input);
    }

    #[test]
    fn short_run_is_untouched() {
        let input: String = (0..3)
            .map(|i| format!("services/billing/src/main/java/com/example/Class{i}.java\n"))
            .collect();
        assert_eq!(apply(&input), input);
    }

    #[test]
    fn four_rows_with_a_long_prefix_fold() {
        let input: String = (0..4)
            .map(|i| format!("services/billing/src/main/java/com/example/Class{i}.java\n"))
            .collect();
        let out = apply(&input);
        assert!(
            out.starts_with("[4 rows relative to services/billing/src/main/java/com/example/]\n")
        );
        assert!(out.len() < input.len());
        assert_eq!(unfold(&out), input);
    }

    #[test]
    fn folds_du_rows_after_the_size_column() {
        let mut input = String::new();
        for i in 0..6 {
            input.push_str(&format!(
                "{}\tgame-core/map/src/main/kotlin/dev/example/Name{i}.kt\n",
                4 * (i + 1)
            ));
        }
        input.push_str("120\tgame-core/map/src/main/kotlin/dev/example\n");
        let out = apply(&input);
        assert!(
            out.starts_with(
                "[7 rows relative to game-core/map/src/main/kotlin/dev/]\n4\texample/Name0.kt\n"
            ),
            "{out}"
        );
        assert_eq!(unfold(&out), input);
    }

    #[test]
    fn folds_windows_paths_with_a_drive_letter() {
        let input: String = (0..6)
            .map(|i| format!("C:\\Users\\dev\\proj\\src\\main\\kotlin\\File{i}.kt:12:text\n"))
            .collect();
        let out = apply(&input);
        assert!(
            out.starts_with(
                "[6 rows relative to C:\\Users\\dev\\proj\\src\\main\\kotlin\\]\nFile0.kt:12:text\n"
            ),
            "{out}"
        );
        assert_eq!(unfold(&out), input);
    }

    #[test]
    fn folds_relative_backslash_lists() {
        let input: String = (0..10)
            .map(|i| format!("services\\billing\\src\\main\\java\\com\\example\\Class{i}.java\n"))
            .collect();
        let out = apply(&input);
        assert!(
            out.starts_with("[10 rows relative to services\\billing\\src\\main\\java\\com\\example\\]\nClass0.java\n"),
            "{out}"
        );
        assert_eq!(unfold(&out), input);
    }

    #[test]
    fn mixed_separators_for_the_same_directory_are_untouched() {
        let input: String = (0..8)
            .map(|i| {
                if i % 2 == 0 {
                    format!("a/b/c/d/e/f/g/File{i}.kt\n")
                } else {
                    format!("a\\b\\c\\d\\e\\f\\g\\File{i}.kt\n")
                }
            })
            .collect();
        assert_eq!(apply(&input), input);
    }

    #[test]
    fn unc_paths_and_a_bare_drive_are_not_folded() {
        let unc: String = (0..8)
            .map(|i| format!("\\\\server\\share\\some\\long\\dir\\file{i}.txt\n"))
            .collect();
        assert_eq!(apply(&unc), unc);
        let drive: String = (0..8).map(|i| format!("C:\\f{i}.txt\n")).collect();
        assert_eq!(apply(&drive), drive);
    }

    #[test]
    fn a_bare_number_line_is_not_a_du_row() {
        let input: String = (0..6)
            .map(|i| format!("{}\tnot a path {i}\n", i + 1))
            .collect();
        assert_eq!(apply(&input), input);
    }

    #[test]
    fn prefix_that_does_not_pay_is_untouched() {
        let input: String = (0..10).map(|i| format!("a/f{i}.rs\n")).collect();
        assert_eq!(apply(&input), input);
    }

    #[test]
    fn no_shared_directory_is_untouched() {
        let input: String = (0..10)
            .map(|i| {
                format!(
                    "{}/file{i}.rs\n",
                    ["src", "lib", "app", "bin", "tests"][i % 5]
                )
            })
            .collect();
        assert_eq!(apply(&input), input);
    }

    #[test]
    fn dot_slash_prefix_is_untouched() {
        let input: String = (0..10).map(|i| format!("./file{i}.rs\n")).collect();
        assert_eq!(apply(&input), input);
    }

    #[test]
    fn non_path_lines_never_fold() {
        let urls: String = (0..10)
            .map(|i| format!("https://example.com/api/v1/items/{i}: ok\n"))
            .collect();
        assert_eq!(apply(&urls), urls);
        let prose: String = (0..10)
            .map(|i| format!("the quick brown fox / jumps over {i}\n"))
            .collect();
        assert_eq!(apply(&prose), prose);
        let diff: String = (0..10)
            .map(|i| format!("+++ b/long/shared/dir/for/test/file{i}.rs\n"))
            .collect();
        assert_eq!(apply(&diff), diff);
    }

    #[test]
    fn token_with_spaces_is_not_a_path() {
        let input: String = (0..10)
            .map(|i| format!("my project/long/shared/dir/for/test/file{i}.rs:1: x\n"))
            .collect();
        assert_eq!(apply(&input), input);
    }

    #[test]
    fn is_idempotent() {
        let once = apply(TSV);
        assert_eq!(apply(&once), once);
    }

    #[test]
    fn preserves_missing_trailing_newline_and_empty_input() {
        let input = TSV.trim_end_matches('\n');
        assert!(!apply(input).ends_with('\n'));
        assert_eq!(apply(""), "");
    }

    #[test]
    fn crlf_input_is_untouched() {
        let input: String = (0..10)
            .map(|i| format!("services/billing/src/main/java/com/example/C{i}.java\r\n"))
            .collect();
        assert_eq!(apply(&input), input);
    }

    #[test]
    fn absolute_paths_keep_their_leading_slash_in_the_header() {
        let input: String = (0..10)
            .map(|i| format!("/Users/dev/project/src/module/File{i}.kt\n"))
            .collect();
        let out = apply(&input);
        assert!(
            out.starts_with("[10 rows relative to /Users/dev/project/src/module/]\nFile0.kt\n"),
            "{out}"
        );
        assert_eq!(unfold(&out), input);
    }

    #[test]
    fn common_dir_prefix_cuts_on_whole_components() {
        assert_eq!(
            common_dir_prefix(&["/a/foobar/x", "/a/foobaz/y"]),
            Some("/a/")
        );
        assert_eq!(common_dir_prefix(&["/x", "/y"]), None);
        assert_eq!(common_dir_prefix(&["a/x", "b/y"]), None);
    }
}
