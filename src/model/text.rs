use super::{Blob, Exclusions, valid_hash};
use crate::storage::{marker_name, seal};
use anyhow::Result;
use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
};
use tempfile::NamedTempFile;

// Bound both allocation and worst-case line diff work on the sync thread.
const MAX_BYTES: u64 = 256 * 1024;
const MAX_LINES: usize = 4096;

pub fn eligible(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, ext)| {
        ["md", "markdown", "txt"]
            .iter()
            .any(|e| ext.eq_ignore_ascii_case(e))
    })
}

pub fn read(objects: &Path, blob: &Blob) -> Option<String> {
    if blob.size > MAX_BYTES || !valid_hash(&blob.hash) {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(objects.join(&blob.hash))
        .ok()?
        .take(blob.size + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 != blob.size
        || bytes.contains(&0)
        || blake3::hash(&bytes).to_hex().as_str() != blob.hash
    {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    (text.lines().count() <= MAX_LINES).then_some(text)
}

// Treat skill metadata as one unit. Never synthesize a header by mixing
// independent edits to different keys, or guess where an unclosed header ends.
fn frontmatter(text: &str) -> Option<&str> {
    let text = text.trim_start_matches('\u{feff}');
    let mut lines = text.split_inclusive('\n');
    if lines.next().is_none_or(|line| line.trim_end() != "---") {
        return Some("");
    }
    let mut end = text.find('\n')? + 1;
    for line in lines {
        end += line.len();
        if matches!(line.trim_end(), "---" | "...") {
            return Some(&text[..end]);
        }
    }
    None
}

fn metadata_preserved(base: &str, a: &str, b: &str, merged: &str) -> bool {
    let [Some(base), Some(a), Some(b), Some(result)] = [base, a, b, merged].map(frontmatter) else {
        return false;
    };
    (a == b && result == a) || (a == base && result == b) || (b == base && result == a)
}

pub(super) fn combine(
    objects: &Path,
    path: &str,
    base: &Blob,
    a: &Blob,
    b: &Blob,
    excluded: &Exclusions,
) -> Result<Option<Blob>> {
    if !eligible(path) || [base, a, b].iter().any(|blob| blob.executable) {
        return Ok(None);
    }
    // Peers must call the diff algorithm with the same argument order.
    let (a, b) = if a < b { (a, b) } else { (b, a) };
    let (Some(base), Some(left), Some(right)) =
        (read(objects, base), read(objects, a), read(objects, b))
    else {
        return Ok(None);
    };
    // An Err contains conflict markers. Never install that text as instructions.
    let Ok(merged) = diffy::merge(&base, &left, &right) else {
        return Ok(None);
    };
    if merged.len() as u64 > MAX_BYTES || merged.lines().count() > MAX_LINES {
        return Ok(None);
    }
    if let Some(name) = marker_name(path)
        && (!metadata_preserved(&base, &left, &right, &merged)
            || (excluded.checks_body(name) && excluded.body_match(merged.as_bytes())?.is_some()))
    {
        return Ok(None);
    }
    let blob = Blob {
        hash: blake3::hash(merged.as_bytes()).to_hex().to_string(),
        size: merged.len() as u64,
        executable: false,
    };
    if !objects.join(&blob.hash).try_exists()? {
        let mut file = NamedTempFile::new_in(objects)?;
        file.write_all(merged.as_bytes())?;
        seal(file, objects, &blob, &blob.hash)?;
    }
    Ok(Some(blob))
}
